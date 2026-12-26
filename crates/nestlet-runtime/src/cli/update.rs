//! `nestlet update`: replace `nestlet` and `nestletd` with a verified release or branch build and bring the installed
//! daemons to it. Nothing changes until the release is verified and the user has agreed.

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(target_os = "linux")]
use std::{
    env,
    error::Error,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
};
use std::{
    fs, io,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    process::Command,
};

use super::{args::Channel, error};
#[cfg(target_os = "linux")]
use super::{bootstrap, daemon, provenance, setup};
use crate::install;

#[cfg(not(target_os = "linux"))]
mod installed;
#[cfg(not(target_os = "linux"))]
pub(super) use installed::run;

/// `X.Y.Z` with a last field of `u64::MAX`, or `X.Y.Z-dev.N`, which so sorts before it.
type Version = (u64, u64, u64, u64);

fn parse(text: &str) -> Option<Version> {
    let number = |text: &str| text.parse().ok().filter(|n: &u64| n.to_string() == text);
    let (base, dev) = match text.split_once("-dev.") {
        Some((base, dev)) => (base, number(dev)?),
        None => (text, u64::MAX),
    };
    let mut parts = base.split('.').map(number);
    let version = (parts.next()??, parts.next()??, parts.next()??, dev);
    parts.next().is_none().then_some(version)
}

fn newest(releases: Vec<String>, channel: &Channel) -> Option<(Version, String)> {
    releases
        .into_iter()
        .filter_map(|text| Some((parse(&text)?, text)))
        .filter(|(version, _)| *channel == Channel::Dev || version.3 == u64::MAX)
        .max()
}

/// The last word `program` prints for `flag`, or `None` when it does not know the flag.
fn ask(program: &Path, flag: &str) -> Option<String> {
    let output = Command::new(program).arg(flag).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let word = text.split_whitespace().last()?.to_owned();
    output.status.success().then_some(word)
}

fn state_version_of(program: &Path) -> Option<i64> {
    ask(program, "--state-version")?.parse().ok()
}

#[cfg(unix)]
/// Whether `path` exists and is this user's: under `sudo`, `HOME` may still be the caller's.
fn mine(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.uid() == rustix::process::geteuid().as_raw())
}

fn channel_file() -> io::Result<PathBuf> {
    #[cfg(unix)]
    if rustix::process::geteuid().is_root() {
        return Ok(Path::new(install::SYSTEM_STATE).join("channel"));
    }
    Ok(install::state_dir()?.join("channel"))
}

fn read_channel(file: &Path) -> io::Result<Channel> {
    let text = match fs::read_to_string(file) {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => {
            return Ok(match install::BRANCH_BUILD {
                Some((branch, _)) => Channel::Branch(branch.to_owned()),
                None => Channel::Stable,
            });
        }
        text => text?,
    };
    let text = text.trim();
    let channel = match text.strip_prefix("branch ") {
        Some(branch) => Channel::branch(branch),
        None => Channel::parse(text),
    };
    channel.ok_or_else(|| {
        error(format!(
            "{} does not name a channel: choose one with `nestlet update --channel stable` or `--channel dev`",
            file.display()
        ))
    })
}

fn write_channel(file: &Path, channel: &Channel) -> io::Result<()> {
    nestlet_vmm::sys::create_private_dir_all(
        file.parent().expect("the channel file has a parent"),
    )?;
    let text = match channel {
        Channel::Stable => "stable\n",
        Channel::Dev => "dev\n",
        Channel::Branch(name) => &format!("branch {name}\n"),
    };
    fs::write(file, text)
}

#[cfg(target_os = "linux")]
/// `bin/<name>` of the archive as an executable file in `dir`, deleted unless it is persisted.
fn extract(archive: &mut fs::File, name: &str, dir: &Path) -> io::Result<tempfile::TempPath> {
    archive.seek(SeekFrom::Start(0))?;
    let decoder = flate2::read::GzDecoder::new(archive);
    let mut archive = tar::Archive::new(decoder.take(bootstrap::UNPACKED_LIMIT));
    let member = format!("bin/{name}");
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path_bytes().as_ref() != member.as_bytes() {
            continue;
        }
        let mut file = tempfile::Builder::new()
            .prefix(".nestlet-")
            .tempfile_in(dir)?;
        io::copy(&mut entry, &mut file)?;
        fs::set_permissions(file.path(), fs::Permissions::from_mode(0o755))?;
        file.as_file().sync_all()?;
        return Ok(file.into_temp_path());
    }
    Err(error(format!("the release has no {member}")))
}

/// The scripts `install.sh` wrote in `data`, the directory of Nestlet in the user's data; the shell
/// startup files only point at them.
#[cfg(unix)]
fn refresh_completions(cli: &Path, data: &Path) -> io::Result<()> {
    for (shell, path) in [
        ("bash", data.join("completion.bash")),
        ("zsh", data.join("completion.zsh")),
        (
            "fish",
            install::config_home()?.join("fish/completions/nestlet.fish"),
        ),
    ] {
        if !mine(&path) {
            continue;
        }
        let output = Command::new(cli).args(["completion", shell]).output()?;
        if !output.status.success() {
            return Err(error(format!("`nestlet completion {shell}` failed")));
        }
        fs::write(&path, output.stdout)?;
    }
    Ok(())
}

/// Whether the user agrees to stop the machines of the running daemons and to a new state database.
fn confirm(user: bool, system: bool) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        return Err(error(if user || system {
            "the update restarts a running daemon, which stops its machines: pass `--yes` to accept"
        } else {
            "the update may not be reversible: pass `--yes` to accept"
        }));
    }
    if user {
        eprintln!("The user daemon will restart and its machines will stop.");
    }
    if system {
        eprintln!(
            "The system daemon will restart and its machines will stop, including those of other users."
        );
    }
    if user || system {
        eprintln!("Machines started with --rm are lost; the others can be started again.");
    }
    eprint!("Continue? [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn install_daemon(cli: &Path, flags: &[&str]) -> io::Result<()> {
    let status = Command::new(cli)
        .args(["daemon", "install"])
        .args(flags)
        .status()?;
    if status.success() {
        return Ok(());
    }
    Err(error(status.to_string()))
}

/// Says that the installed version, newer than `name` of the channel, stays.
fn ahead(channel: &Channel, name: &str, own: &str) {
    println!(
        "nestlet {own} is ahead of the {channel} ({name}): `nestlet update --channel {}` goes back",
        if *channel == Channel::Dev {
            "dev"
        } else {
            "stable"
        }
    );
}

/// Whether `state`, the state database of the version `name`, is newer than `current`, that of the
/// installed one. A version that could not open the database is refused.
fn newer_state(state: Option<i64>, current: i64, name: &str) -> io::Result<bool> {
    match state {
        None => Err(error(format!(
            "nestlet {name} does not say which state database it uses, so it may be unable to open yours; nothing changed"
        ))),
        Some(state) if state < current => Err(error(format!(
            "nestlet {name} uses version {state} of the state database and yours may already be at version {current}: its daemon would not start. Wait for a version that reads it; nothing changed"
        ))),
        Some(state) => Ok(state > current),
    }
}

fn announce(
    own: &str,
    name: &str,
    channel: &Channel,
    choice: &Option<Channel>,
    saved: &io::Result<Channel>,
) {
    println!("Update from nestlet {own} to {name} ({channel}).");
    if *choice == Some(Channel::Dev) && !matches!(saved, Ok(Channel::Dev)) {
        println!(
            "Development versions may change the state database. Going back can then have to wait for a stable version that reads it."
        );
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn run(choice: Option<Channel>, yes: bool) -> Result<u8, Box<dyn Error>> {
    if !cfg!(target_arch = "x86_64") {
        return Err(error("nestlet update supports Linux x86-64 only").into());
    }
    let cli = env::current_exe()?;
    let dir = cli
        .parent()
        .ok_or_else(|| error("cannot locate the directory of nestlet"))?;
    if rustix::process::geteuid().is_root() {
        setup::trusted_source(&cli)?;
    }
    rustix::fs::access(
        dir,
        rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK,
    )
    .map_err(|failure| {
        error(format!(
            "cannot write to {}: {failure}; use `sudo {} update`",
            dir.display(),
            cli.display()
        ))
    })?;
    let channel_file = channel_file()?;
    let saved = read_channel(&channel_file);
    let channel = match (&choice, &saved) {
        (Some(channel), _) | (None, Ok(channel)) => channel,
        (None, Err(failure)) => return Err(error(failure.to_string()).into()),
    };

    let own = install::build_version();
    let installed = parse(install::VERSION).ok_or_else(|| error("this build has no version"))?;
    let (mut target, mut name, build) = if let Channel::Branch(branch) = channel {
        let build = provenance::branch_build(branch, None).await?;
        let base = build.version.split('+').next().and_then(parse);
        let target = base.ok_or_else(|| error("the build of the branch has no version"))?;
        (target, build.version.clone(), Some(build))
    } else {
        let (target, name) = newest(provenance::releases().await?, channel)
            .ok_or_else(|| error(format!("no version is published in the {channel}")))?;
        (target, name, None)
    };
    // A branch build is not a version of a channel, so it is never ahead of one.
    if choice.is_none() && build.is_none() && install::BRANCH_BUILD.is_none() && target < installed
    {
        ahead(channel, &name, &own);
        (target, name) = (installed, own.clone());
    }

    let host = dir.join("nestletd");
    let replace = own != name || ask(&host, "--version").as_ref() != Some(&name);
    // Only an explicit channel takes a daemon back: another user may have updated the system one.
    let system_host = setup::system_host();
    let system = system_host.exists()
        && ask(&system_host, "--version").is_none_or(|found| {
            found != name && (choice.is_some() || parse(&found).is_none_or(|found| found <= target))
        });
    let units = install::config_home()
        .is_ok_and(|config| mine(&config.join("systemd/user/nestletd.service")));
    // Without units, guest assets tell that the user runs `nestletd` by hand.
    let user = install::data_home().is_ok_and(|data| {
        (units || mine(&data.join("nestlet/guest")))
            && (replace || !install::guest_dir(&data).is_dir())
    });
    if !(replace || system || user) {
        if choice.is_some() {
            write_channel(&channel_file, channel)?;
        }
        println!("nestlet {name} is up to date ({channel})");
        return Ok(0);
    }

    let mut archive = None;
    let mut state = Some(crate::SCHEMA_VERSION);
    if replace {
        let mut file = if let Some(build) = &build {
            println!("Verifying the build {name} of the {channel}.");
            provenance::verified_branch(build).await?
        } else {
            println!("Verifying the official Nestlet {name} release.");
            provenance::verified_release(&name).await?
        };
        bootstrap::validate_archive(&mut file)?;
        state = state_version_of(&extract(&mut file, "nestletd", dir)?);
        archive = Some(file);
    }
    let current = [Some(&host), system.then_some(&system_host)]
        .into_iter()
        .flatten()
        .filter_map(|program| state_version_of(program))
        .fold(crate::SCHEMA_VERSION, i64::max);
    let new_state = newer_state(state, current, &name)?;

    announce(&own, &name, channel, &choice, &saved);
    // Two branches can give the same number to different databases, so this one is always asked.
    let risky = build.is_some() && new_state;
    if risky {
        println!(
            "This branch changes the state database, and a branch can still change it again: other versions may be unable to open it. Use a test machine."
        );
    }
    let user_running = user && units && daemon::active(true)?;
    let system_running = system && daemon::active(false)?;
    if (risky || user_running || system_running) && !yes && !confirm(user_running, system_running)?
    {
        eprintln!("Nothing changed.");
        return Ok(1);
    }

    let new = match &mut archive {
        Some(archive) => Some((
            extract(archive, "nestletd", dir)?,
            extract(archive, "nestlet", dir)?,
        )),
        None => None,
    };
    if choice.is_some() {
        write_channel(&channel_file, channel)?;
    }
    let mut failures = Vec::new();
    if let Some((new_host, new_cli)) = new {
        // The CLI goes last: stopped in between, it still sees an older version and updates again.
        new_host.persist(&host).map_err(|e| e.error)?;
        new_cli.persist(&cli).map_err(|e| e.error)?;
        println!(
            "ok       nestlet and nestletd {name} installed in {}",
            dir.display()
        );
        let completions =
            install::data_home().and_then(|data| refresh_completions(&cli, &data.join("nestlet")));
        if let Err(failure) = completions {
            failures.push(format!(
                "the shell completion is still the old one ({failure}): run install.sh again"
            ));
        }
    }
    if user {
        let flags: &[&str] = if units {
            &["--user"]
        } else {
            &["--user", "--no-units"]
        };
        let updated = install_daemon(&cli, flags).and_then(|()| {
            if units {
                daemon::systemctl(true, &["try-restart", daemon::SERVICE])?;
            }
            Ok(())
        });
        if let Err(failure) = updated {
            failures.push(format!(
                "the user daemon is not updated ({failure}): run `nestlet daemon install {}`{}",
                flags.join(" "),
                if units {
                    " and then `nestlet daemon restart --user`"
                } else {
                    ""
                }
            ));
        } else if !units {
            println!("note     restart any `nestletd` you started yourself");
        }
    }
    if system && let Err(failure) = install_daemon(&cli, &[]) {
        failures.push(format!(
            "the system daemon is not updated ({failure}): run `nestlet daemon install`"
        ));
    }
    if failures.is_empty() {
        println!("nestlet {name} is ready");
        return Ok(0);
    }
    for failure in &failures {
        eprintln!("nestlet update: {failure}");
    }
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_choose_the_highest_version_they_offer() {
        let releases = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let pick =
            |names: &[&str], channel| newest(releases(names), &channel).map(|(_, name)| name);
        let all = ["0.7.0", "0.7.1-dev.10", "0.7.1-dev.9", "0.6.10"];
        assert_eq!(pick(&all, Channel::Stable).unwrap(), "0.7.0");
        assert_eq!(pick(&all, Channel::Dev).unwrap(), "0.7.1-dev.10");
        let released = ["0.7.1-dev.10", "0.7.1"];
        assert_eq!(pick(&released, Channel::Dev).unwrap(), "0.7.1");
        assert_eq!(pick(&["0.7.1-dev.1"], Channel::Stable), None);
        for bad in [
            "",
            "0.7",
            "0.7.0.1",
            "01.7.0",
            "+1.7.0",
            "0.7.0-rc.1",
            "0.7.0-dev.",
            "0.7.0-dev.01",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_channel_is_stable_until_chosen_and_a_damaged_file_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nestlet/channel");
        assert_eq!(read_channel(&file).unwrap(), Channel::Stable);
        for channel in [Channel::Dev, Channel::Branch("feat/x".into())] {
            write_channel(&file, &channel).unwrap();
            assert_eq!(read_channel(&file).unwrap(), channel);
        }
        fs::write(&file, "beta\n").unwrap();
        let failure = read_channel(&file).unwrap_err().to_string();
        assert!(failure.contains(file.to_str().unwrap()), "{failure}");
    }
}
