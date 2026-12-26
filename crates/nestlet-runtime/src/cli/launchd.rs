//! `nestlet daemon` on macOS: the host is a launch agent of the current user, which launchd starts
//! at login.

use std::{
    env, fs, io,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use super::args::InstallOptions;
use crate::install;

/// How long launchd waits for the host to stop its machines before it kills it.
const EXIT_TIMEOUT: Duration = Duration::from_secs(crate::host_grpc::SHUTDOWN_BOUND.as_secs() + 20);
/// How long a host that launchd started may take to answer: it verifies the guest files first.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// What the host reads from its environment: launchd gives an agent nothing of the user's shell.
const ENVIRONMENT: [&str; 4] = [
    "NESTLET_CONFIG",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
    "XDG_STATE_HOME",
];

fn domain() -> String {
    // SAFETY: reads this process's own user id.
    format!("gui/{}", unsafe { libc::getuid() })
}

fn target() -> String {
    format!("{}/{}", domain(), install::LAUNCH_AGENT)
}

fn launchctl(args: &[&str]) -> io::Result<Output> {
    Command::new("launchctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| io::Error::new(error.kind(), format!("cannot run launchctl: {error}")))
}

fn failure(args: &[&str], output: &Output) -> io::Error {
    let said = String::from_utf8_lossy(&output.stderr);
    io::Error::other(format!(
        "launchctl {} failed ({}): {}",
        args.join(" "),
        output.status,
        said.trim()
    ))
}

fn ask(args: &[&str]) -> io::Result<()> {
    let output = launchctl(args)?;
    if output.status.success() {
        return Ok(());
    }
    Err(failure(args, &output))
}

/// Whether launchd has the agent. Only the exit code is read: launchd documents its text as
/// unstable, and 113 is its answer for a service it does not have.
fn loaded() -> io::Result<bool> {
    let args = ["print", &target()];
    let output = launchctl(&args)?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(113) => Ok(false),
        _ => Err(failure(&args, &output)),
    }
}

/// Take the agent out of launchd, which ends the host, and wait until it is gone.
fn unload() -> io::Result<()> {
    if !loaded()? {
        return Ok(());
    }
    let args = ["bootout", &target()];
    let output = launchctl(&args)?;
    let deadline = Instant::now() + EXIT_TIMEOUT + Duration::from_secs(5);
    // `bootout` may return while the host is still ending; what launchd has says when it ended.
    while loaded()? {
        if Instant::now() > deadline {
            return Err(failure(&args, &output));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Hand the agent to launchd, which starts the host, and wait until it answers.
fn load(agent: &Path, socket: &Path) -> io::Result<()> {
    let agent = agent
        .to_str()
        .ok_or_else(|| io::Error::other("the launch agent's path is not UTF-8"))?;
    if let Some(directory) = socket.parent() {
        nestlet_vmm::sys::create_private_dir_all(directory)?;
    }
    let cause = install::start_error_file(socket);
    let _ = fs::remove_file(&cause);
    ask(&["enable", &target()])?;
    ask(&["bootstrap", &domain(), agent])?;
    let deadline = Instant::now() + START_TIMEOUT;
    while UnixStream::connect(socket).is_err() {
        if cause.exists() || Instant::now() > deadline {
            return Err(silent(socket));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Why an agent launchd has does not answer.
fn silent(socket: &Path) -> io::Error {
    let cause = install::read_start_error(&install::start_error_file(socket));
    io::Error::other(match cause {
        None => format!(
            "the host does not answer at {}: see `nestlet daemon logs`",
            socket.display()
        ),
        Some(cause) => format!("the host did not start: {cause}"),
    })
}

fn agent_file() -> io::Result<PathBuf> {
    let home = env::home_dir()
        .filter(|home| home.is_absolute())
        .ok_or_else(|| io::Error::other("this user has no home directory"))?;
    Ok(home
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", install::LAUNCH_AGENT)))
}

/// The program the agent starts, or none when no host was set up.
pub(super) fn program() -> io::Result<Option<PathBuf>> {
    let list = match fs::read_to_string(agent_file()?) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        list => list?,
    };
    // An agent without one is still a set up host, which `daemon install` repairs.
    Ok(Some(listed_program(&list).unwrap_or_default()))
}

/// The program of a list that [`property_list`] wrote.
fn listed_program(list: &str) -> Option<PathBuf> {
    let (_, arguments) = list.split_once("<key>ProgramArguments</key>")?;
    let (value, _) = arguments
        .split_once("<string>")?
        .1
        .split_once("</string>")?;
    Some(
        value
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&")
            .into(),
    )
}

fn log_file() -> io::Result<PathBuf> {
    Ok(install::state_dir()?.join("nestletd.log"))
}

/// `value` as the text of a property list element.
fn text(value: &Path) -> io::Result<String> {
    let value = value
        .to_str()
        .filter(|value| !value.chars().any(char::is_control))
        .ok_or_else(|| {
            io::Error::other(format!(
                "{} cannot be written in a launch agent",
                value.display()
            ))
        })?;
    Ok(value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;"))
}

/// The agent's property list. A host that fails is started again after a minute; one that ends
/// well, as `nestlet daemon stop` asks, is not.
fn property_list(host: &Path, log: &Path, environment: &[(&str, PathBuf)]) -> io::Result<String> {
    let mut variables = String::new();
    for (name, value) in environment {
        variables += &format!(
            "\n    <key>{name}</key>\n    <string>{}</string>",
            text(value)?
        );
    }
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by `nestlet daemon install`, which replaces it. -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{host}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>{variables}
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>60</integer>
  <key>ExitTimeOut</key>
  <integer>{exit}</integer>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>SoftResourceLimits</key>
  <dict>
    <key>NumberOfFiles</key>
    <integer>4096</integer>
  </dict>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        label = install::LAUNCH_AGENT,
        host = text(host)?,
        exit = EXIT_TIMEOUT.as_secs(),
        log = text(log)?,
    ))
}

/// The variables of this process that say where the host keeps its files.
fn environment() -> io::Result<Vec<(&'static str, PathBuf)>> {
    let mut found = Vec::new();
    for name in ENVIRONMENT {
        let Some(value) = env::var_os(name).filter(|value| !value.is_empty()) else {
            continue;
        };
        let value = PathBuf::from(value);
        if !value.is_absolute() {
            return Err(io::Error::other(format!(
                "{name} is {}: the host needs an absolute path",
                value.display()
            )));
        }
        found.push((name, value));
    }
    Ok(found)
}

pub(super) fn setup(options: &InstallOptions) -> io::Result<u8> {
    // SAFETY: reads this process's own effective user id.
    if unsafe { libc::geteuid() } == 0 {
        return Err(io::Error::other(
            "a system host is not available on macOS: run `nestlet daemon install` as your user, without sudo",
        ));
    }
    if options.linger {
        return Err(io::Error::other(
            "--linger is not available on macOS: the host runs while you are logged in",
        ));
    }
    if options.assets.is_some() {
        return Err(io::Error::other(
            "--assets is not available on macOS: the guest files come with the program",
        ));
    }
    println!(
        "nestlet daemon install (nestlet {})",
        install::build_version()
    );
    install::check_engine()?;
    println!("ok       program and guest files verified");
    if options.no_units {
        println!("skipped  launch agent (--no-units): run `nestletd`");
        return Ok(0);
    }
    let agent = agent_file()?;
    let log = log_file()?;
    let list = property_list(&install::beside("nestletd")?, &log, &environment()?)?;
    let socket = install::default_socket()?;
    if loaded()? {
        super::warn_machines();
        unload()?;
    }
    for directory in [agent.parent(), log.parent()].into_iter().flatten() {
        nestlet_vmm::sys::create_private_dir_all(directory)?;
    }
    fs::write(&agent, list)?;
    // launchd refuses an agent that others may write, which a permissive umask allows.
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o644))?;
    load(&agent, &socket)?;
    println!(
        "ok       host running, and at each login: {}",
        agent.display()
    );
    println!(
        "ok       socket, NESTLET_SOCKET for the SDKs: {}",
        socket.display()
    );
    println!("nestlet daemon install done: `nestlet run -it alpine /bin/sh`");
    Ok(0)
}

pub(super) fn run(action: &str, verbose: bool, follow: bool) -> io::Result<u8> {
    let agent = agent_file()?;
    let socket = install::default_socket()?;
    let done = match action {
        "status" => return status(&agent, &socket, verbose),
        "logs" => return logs(follow),
        "stop" => {
            super::warn_machines();
            unload()?;
            "stopped"
        }
        "start" | "restart" => {
            if !agent.exists() {
                return Err(io::Error::other(
                    "no host is installed: run `nestlet daemon install`",
                ));
            }
            let restart = action == "restart";
            if restart {
                super::warn_machines();
            }
            if restart || !(loaded()? && UnixStream::connect(&socket).is_ok()) {
                unload()?;
                load(&agent, &socket)?;
            }
            if restart { "restarted" } else { "started" }
        }
        _ => return Err(io::Error::other("unknown daemon action")),
    };
    println!("Daemon {done}.");
    Ok(0)
}

fn status(agent: &Path, socket: &Path, verbose: bool) -> io::Result<u8> {
    let state = match loaded()? {
        false => "STOPPED",
        true if UnixStream::connect(socket).is_ok() => "RUNNING",
        true => return Err(silent(socket)),
    };
    println!("DAEMON  {state}\nSCOPE   User");
    if verbose {
        println!("SOCKET  {}\nAGENT   {}", socket.display(), agent.display());
    }
    Ok(0)
}

fn logs(follow: bool) -> io::Result<u8> {
    let status = Command::new("/usr/bin/tail")
        .args(if follow {
            ["-n", "200", "-F"].as_slice()
        } else {
            &["-n", "+1"]
        })
        .arg(log_file()?)
        .status()?;
    Ok(u8::from(!status.success()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_of_an_agent_is_read_as_it_was_written() {
        let host = Path::new("/Users/a&b <c>&lt;/nestletd");
        let list = property_list(host, Path::new("/tmp/log"), &[]).unwrap();
        assert_eq!(listed_program(&list).unwrap(), host);
    }
}
