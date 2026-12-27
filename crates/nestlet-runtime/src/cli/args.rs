use std::{
    ffi::{OsStr, OsString},
    io,
    path::PathBuf,
};

use super::wire;

/// A parsed command line: the host to talk to (`--host`, before the command) and the command.
#[derive(Debug, PartialEq)]
pub(super) struct Invocation {
    pub host: Option<PathBuf>,
    pub command: Command,
}

/// The options of `daemon install`.
#[derive(Debug, PartialEq)]
pub(super) struct InstallOptions {
    /// Install a host for the current user instead of a system host; a Mac has no other.
    pub user: bool,
    /// Install from this directory instead of downloading.
    pub assets: Option<PathBuf>,
    /// Leave systemd or launchd alone.
    pub no_units: bool,
    /// Run `loginctl enable-linger` so the user service survives logout.
    pub linger: bool,
}

/// One `--volume NAME:GUEST_PATH[:OPTIONS]` of `run`; the host validates all of it.
#[derive(Debug, PartialEq)]
pub(super) struct Mount {
    pub volume: String,
    pub path: String,
    pub read_only: bool,
    pub guest_uid: Option<u32>,
    pub guest_gid: Option<u32>,
}

/// `cp [--exclude NAME]... SOURCE DEST`, one side being `MACHINE:PATH`.
#[derive(Debug, PartialEq)]
pub(super) struct Transfer {
    pub machine: String,
    /// The absolute path in the machine.
    pub guest: String,
    pub local: PathBuf,
    /// Whether the local side is the source.
    pub into_machine: bool,
    pub exclude: Vec<String>,
}

/// `--volume-mode` of `snapshot` and `fork`: absent is left to the host, which refuses it when
/// the machine has directory mounts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum VolumeMode {
    Shared,
    Copy,
}

/// Which releases `update` offers.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Channel {
    Stable,
    Dev,
    Branch(String),
}

impl Channel {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text {
            "stable" => Some(Self::Stable),
            "dev" => Some(Self::Dev),
            _ => None,
        }
    }

    /// A branch name GitHub could have; everything else is refused before it reaches a URL.
    pub(super) fn branch(name: &str) -> Option<Self> {
        let valid = !name.is_empty()
            && name.len() <= 255
            && !name.starts_with(['-', '/'])
            && !name.contains(|c: char| c.is_whitespace() || c.is_control());
        valid.then(|| Self::Branch(name.to_owned()))
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stable => f.write_str("stable channel"),
            Self::Dev => f.write_str("dev channel"),
            Self::Branch(name) => write!(f, "branch {name}"),
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Command {
    Version,
    Help,
    HelpFor(String),
    Completion(String),
    /// The names shell completion offers, of the machines in this state or of all.
    CompletionMachines(Option<wire::MachineState>),
    Daemon {
        action: String,
        user: bool,
        verbose: bool,
        follow: bool,
    },
    List,
    Setup(InstallOptions),
    Update {
        channel: Option<Channel>,
        yes: bool,
    },
    Run {
        image: Option<String>,
        /// `--snapshot NAME`: boots it instead of an image, so what follows is the command.
        snapshot: Option<String>,
        argv: Vec<String>,
        stdin: bool,
        tty: bool,
        network: bool,
        remove: bool,
        name: Option<String>,
        mounts: Vec<Mount>,
    },
    Exec {
        machine: String,
        argv: Vec<String>,
        stdin: bool,
        tty: bool,
    },
    Copy(Transfer),
    Stop(String),
    Start(String),
    Rm {
        machine: String,
        force: bool,
    },
    /// `volume create NAME [--path DIR]`; the host validates the name and the path.
    VolumeCreate {
        name: String,
        path: Option<String>,
    },
    VolumeOpen(String),
    VolumeRm(String),
    Snapshot {
        machine: String,
        name: String,
        memory: bool,
        volume_mode: Option<VolumeMode>,
    },
    Snapshots,
    SnapshotRm(String),
    Fork {
        machine: String,
        name: Option<String>,
        volume_mode: Option<VolumeMode>,
    },
}

// The parser and shell completion share this command/option vocabulary.
pub(super) const COMPLETIONS: &[(&str, &[&str])] = &[
    (
        "",
        &[
            "daemon",
            "run",
            "exec",
            "cp",
            "ps",
            "list",
            "stop",
            "start",
            "rm",
            "volume",
            "snapshot",
            "snapshots",
            "fork",
            "update",
            "completion",
            "help",
            "--host",
            "--help",
            "--version",
        ],
    ),
    (
        "daemon",
        &[
            "install", "status", "start", "stop", "restart", "logs", "--help",
        ],
    ),
    (
        "daemon install",
        &["--user", "--assets", "--no-units", "--linger", "--help"],
    ),
    ("daemon status", &["--user", "--verbose", "--help"]),
    ("daemon logs", &["--user", "--follow", "--help"]),
    ("daemon start", &["--user", "--help"]),
    ("daemon stop", &["--user", "--help"]),
    ("daemon restart", &["--user", "--help"]),
    ("volume", &["create", "open", "rm", "--help"]),
    ("volume create", &["--path", "--help"]),
    (
        "run",
        &[
            "-i",
            "-t",
            "-it",
            "--rm",
            "--name",
            "--network",
            "--volume",
            "--snapshot",
            "--help",
        ],
    ),
    ("exec", &["-i", "-t", "-it", "--help"]),
    ("cp", &["--exclude", "--help"]),
    ("rm", &["-f", "--help"]),
    ("snapshot", &["--memory", "--volume-mode", "--help"]),
    ("snapshots", &["rm", "--help"]),
    ("fork", &["--name", "--volume-mode", "--help"]),
    ("update", &["--channel", "--branch", "--yes", "--help"]),
    ("completion", &["bash", "zsh", "fish", "--help"]),
];

fn accepts(context: &str, value: &str) -> bool {
    COMPLETIONS
        .iter()
        .find(|(name, _)| *name == context)
        .is_some_and(|(_, values)| values.contains(&value))
}

pub(super) fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Invocation> {
    let mut args = args.into_iter().peekable();
    let mut host = None;
    if let Some(first) = args.peek().and_then(|arg| arg.to_str()) {
        if first == "--host" {
            args.next();
            host = Some(args.next().ok_or_else(invalid)?.into());
        } else if let Some(path) = first.strip_prefix("--host=") {
            host = Some(path.into());
            args.next();
        }
    }
    let command = parse_command(args)?;
    Ok(Invocation { host, command })
}

fn parse_setup(args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut args = args;
    let mut options = InstallOptions {
        user: false,
        assets: None,
        no_units: false,
        linger: false,
    };
    while let Some(arg) = args.next() {
        if !arg.to_str().is_some_and(|value| {
            accepts("daemon install", value.split('=').next().unwrap_or(value))
        }) {
            return Err(invalid());
        }
        match arg.to_str() {
            Some("--no-units") => options.no_units = true,
            Some("--user") => options.user = true,
            Some("--linger") => options.linger = true,
            Some("--assets") => options.assets = Some(args.next().ok_or_else(invalid)?.into()),
            Some(other) if other.starts_with("--assets=") => {
                options.assets = Some(other["--assets=".len()..].into());
            }
            _ => return Err(invalid()),
        }
    }
    Ok(Command::Setup(options))
}

fn parse_update(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let (mut channel, mut yes) = (None, false);
    while let Some(arg) = args.next() {
        let arg = arg.into_string().map_err(|_| invalid())?;
        if !accepts("update", arg.split('=').next().unwrap_or(&arg)) {
            return Err(invalid());
        }
        if arg == "--yes" && !yes {
            yes = true;
            continue;
        }
        let (option, value) = match arg.split_once('=') {
            Some((option, value)) => (option, value.to_owned()),
            None => (
                arg.as_str(),
                args.next()
                    .and_then(|value| value.into_string().ok())
                    .unwrap_or_default(),
            ),
        };
        let chosen = match option {
            "--channel" => Channel::parse(&value)
                .ok_or_else(|| io::Error::other("the channel is `stable` or `dev`"))?,
            "--branch" => Channel::branch(&value)
                .ok_or_else(|| io::Error::other("--branch needs the name of a branch"))?,
            _ => return Err(invalid()),
        };
        if channel.replace(chosen).is_some() {
            return Err(io::Error::other(
                "choose one --channel or one --branch, not several",
            ));
        }
    }
    Ok(Command::Update { channel, yes })
}

fn parse_volume(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let Some(subcommand) = args.next() else {
        return Ok(Command::HelpFor("volume".into()));
    };
    let mut args = args.peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        args.next();
        if args.next().is_none() {
            return Ok(Command::HelpFor(format!(
                "volume {}",
                subcommand.to_string_lossy()
            )));
        }
        return Err(invalid());
    }
    if !subcommand
        .to_str()
        .is_some_and(|name| accepts("volume", name) && !name.starts_with('-'))
    {
        return Err(invalid());
    }
    let name = parse_machine(args.by_ref())?;
    if subcommand == "open" || subcommand == "rm" {
        if args.next().is_some() {
            return Err(invalid());
        }
        return Ok(if subcommand == "open" {
            Command::VolumeOpen(name)
        } else {
            Command::VolumeRm(name)
        });
    }
    if subcommand != "create" {
        return Err(invalid());
    }
    let mut path = None;
    while let Some(arg) = args.next() {
        let arg = arg.into_string().map_err(|_| invalid())?;
        if !accepts("volume create", arg.split('=').next().unwrap_or(&arg)) {
            return Err(invalid());
        }
        let value = if arg == "--path" {
            args.next()
                .ok_or_else(invalid)?
                .into_string()
                .map_err(|_| invalid())?
        } else if let Some(value) = arg.strip_prefix("--path=") {
            value.to_owned()
        } else {
            return Err(invalid());
        };
        if path.replace(reference(value)?).is_some() {
            return Err(invalid());
        }
    }
    Ok(Command::VolumeCreate { name, path })
}

/// `NAME:GUEST_PATH[:OPTIONS]`, OPTIONS being comma-separated `ro`, `rw`, `uid=N` and `gid=N`.
fn parse_mount(value: &str) -> io::Result<Mount> {
    let mut parts = value.splitn(3, ':');
    let volume = reference(parts.next().unwrap_or_default().to_owned())?;
    let path = reference(parts.next().ok_or_else(invalid)?.to_owned())?;
    let mut mount = Mount {
        volume,
        path,
        read_only: false,
        guest_uid: None,
        guest_gid: None,
    };
    for option in parts
        .next()
        .into_iter()
        .flat_map(|options| options.split(','))
    {
        match option {
            "ro" => mount.read_only = true,
            "rw" => mount.read_only = false,
            _ => {
                let id = |value: &str| value.parse::<u32>().map_err(|_| invalid());
                if let Some(uid) = option.strip_prefix("uid=") {
                    mount.guest_uid = Some(id(uid)?);
                } else if let Some(gid) = option.strip_prefix("gid=") {
                    mount.guest_gid = Some(id(gid)?);
                } else {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(mount)
}

fn parse_mode(value: &str) -> io::Result<VolumeMode> {
    match value {
        "shared" => Ok(VolumeMode::Shared),
        "copy" => Ok(VolumeMode::Copy),
        _ => Err(invalid()),
    }
}

/// `snapshot MACHINE NAME [--memory] [--volume-mode MODE]` and `fork MACHINE [--name NAME] [--volume-mode MODE]`.
fn parse_checkpoint(
    command: &str,
    mut args: impl Iterator<Item = OsString>,
) -> io::Result<Command> {
    let machine = parse_machine(args.by_ref())?;
    let snapshot = command == "snapshot";
    let mut name = if snapshot {
        Some(parse_machine(args.by_ref())?)
    } else {
        None
    };
    let mut volume_mode = None;
    let mut memory = false;
    let mut named = false;
    while let Some(arg) = args.next() {
        let arg = arg.into_string().map_err(|_| invalid())?;
        let mut value = |flag: &str| -> io::Result<String> {
            match arg.strip_prefix(&format!("{flag}=")) {
                Some(value) => Ok(value.to_owned()),
                None => args
                    .next()
                    .ok_or_else(invalid)?
                    .into_string()
                    .map_err(|_| invalid()),
            }
        };
        if !accepts(command, arg.split('=').next().unwrap_or(&arg)) {
            return Err(invalid());
        }
        if arg == "--volume-mode" || arg.starts_with("--volume-mode=") {
            if volume_mode
                .replace(parse_mode(&value("--volume-mode")?)?)
                .is_some()
            {
                return Err(invalid());
            }
        } else if arg == "--memory" && !memory {
            memory = true;
        } else if !snapshot && (arg == "--name" || arg.starts_with("--name=")) {
            if std::mem::replace(&mut named, true) {
                return Err(invalid());
            }
            name = Some(reference(value("--name")?)?);
        } else {
            return Err(invalid());
        }
    }
    Ok(if snapshot {
        Command::Snapshot {
            machine,
            name: name.unwrap_or_default(),
            memory,
            volume_mode,
        }
    } else {
        Command::Fork {
            machine,
            name,
            volume_mode,
        }
    })
}

/// `MACHINE:PATH` with an absolute PATH; anything else is a local path. On Windows a drive letter
/// is one.
fn remote(arg: &OsStr, windows: bool) -> Option<(&str, &str)> {
    let (machine, path) = arg.to_str()?.split_once(':')?;
    let drive = windows && machine.len() == 1 && machine.as_bytes()[0].is_ascii_alphabetic();
    (!drive
        && !machine.is_empty()
        && !machine.contains(['/', '\\'])
        && path.starts_with('/')
        && !path.contains('\0'))
    .then_some((machine, path))
}

fn parse_copy(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let (mut exclude, mut operands, mut separator) = (Vec::new(), Vec::new(), false);
    while let Some(arg) = args.next() {
        let text = arg.to_str().unwrap_or_default();
        if !separator && text == "--" {
            separator = true;
        } else if !separator && text.starts_with('-') {
            let name = if text == "--exclude" {
                args.next().and_then(|value| value.into_string().ok())
            } else {
                text.strip_prefix("--exclude=").map(str::to_owned)
            }
            .ok_or_else(invalid)?;
            if matches!(name.as_str(), "" | "." | "..") || name.contains(std::path::is_separator) {
                return Err(io::Error::other(
                    "--exclude takes the name of a file or directory, not a path",
                ));
            }
            exclude.push(name);
        } else {
            operands.push(arg);
        }
    }
    let [source, dest]: [OsString; 2] = operands.try_into().map_err(|_| invalid())?;
    let windows = cfg!(windows);
    let (side, local, into_machine) = match (remote(&source, windows), remote(&dest, windows)) {
        (Some(side), None) => (side, &dest, false),
        (None, Some(side)) => (side, &source, true),
        _ => {
            return Err(io::Error::other(
                "exactly one of SOURCE and DEST must be MACHINE:PATH, with an absolute PATH",
            ));
        }
    };
    if local.is_empty() {
        return Err(invalid());
    }
    Ok(Command::Copy(Transfer {
        machine: side.0.to_owned(),
        guest: side.1.to_owned(),
        local: local.into(),
        into_machine,
        exclude,
    }))
}

fn parse_command(args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut args = args;
    let Some(command) = args.next() else {
        return Ok(Command::Help);
    };
    if command == "setup" {
        return Err(io::Error::other(
            "`nestlet setup` was replaced by `nestlet daemon install`; add `--user` for a user host",
        ));
    }
    if command != "--help"
        && command != "-h"
        && !command.to_str().is_some_and(|name| accepts("", name))
    {
        return Err(invalid());
    }
    if command == "daemon" {
        let Some(action) = args.next() else {
            return Ok(Command::HelpFor("daemon".into()));
        };
        let action = action.into_string().map_err(|_| invalid())?;
        let rest = args.collect::<Vec<_>>();
        if matches!(action.as_str(), "--help" | "-h") && rest.is_empty() {
            return Ok(Command::HelpFor("daemon".into()));
        }
        if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
            if matches!(
                action.as_str(),
                "install" | "status" | "start" | "stop" | "restart" | "logs"
            ) {
                return Ok(Command::HelpFor(format!("daemon {action}")));
            }
            return Err(invalid());
        }
        if action == "install" {
            return parse_setup(rest.into_iter());
        }
        if !accepts("daemon", &action) || action.starts_with('-') {
            return Err(invalid());
        }
        let (mut user, mut verbose, mut follow) = (false, false, false);
        for arg in rest {
            if !arg
                .to_str()
                .is_some_and(|value| accepts(&format!("daemon {action}"), value))
            {
                return Err(invalid());
            }
            if arg == "--user" && !user {
                user = true;
            } else if arg == "--verbose" && action == "status" && !verbose {
                verbose = true;
            } else if arg == "--follow" && action == "logs" && !follow {
                follow = true;
            } else {
                return Err(invalid());
            }
        }
        return Ok(Command::Daemon {
            action,
            user,
            verbose,
            follow,
        });
    }
    if command == "completion" {
        let shell = args
            .next()
            .ok_or_else(invalid)?
            .into_string()
            .map_err(|_| invalid())?;
        if shell == "machines" {
            let state = match args.next() {
                None => None,
                Some(state) if state == "running" => Some(wire::MachineState::Running),
                Some(state) if state == "stopped" => Some(wire::MachineState::Stopped),
                Some(_) => return Err(invalid()),
            };
            return match args.next() {
                None => Ok(Command::CompletionMachines(state)),
                Some(_) => Err(invalid()),
            };
        }
        return if args.next().is_none() {
            if shell == "--help" || shell == "-h" {
                Ok(Command::HelpFor("completion".into()))
            } else {
                Ok(Command::Completion(shell))
            }
        } else {
            Err(invalid())
        };
    }
    if command == "--version" {
        return if args.next().is_none() {
            Ok(Command::Version)
        } else {
            Err(invalid())
        };
    }
    let mut args = args.peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        args.next();
        if args.next().is_none() {
            return Ok(Command::HelpFor(
                command.into_string().map_err(|_| invalid())?,
            ));
        }
        return Err(invalid());
    }
    if command == "help" || command == "--help" || command == "-h" {
        return if args.next().is_none() {
            Ok(Command::Help)
        } else {
            Err(invalid())
        };
    }
    if command == "ps" || command == "list" {
        return if args.next().is_none() {
            Ok(Command::List)
        } else {
            Err(invalid())
        };
    }
    if command == "stop" || command == "start" {
        let machine = parse_machine(args.by_ref())?;
        if args.next().is_some() {
            return Err(invalid());
        }
        return Ok(if command == "stop" {
            Command::Stop(machine)
        } else {
            Command::Start(machine)
        });
    }
    if command == "cp" {
        return parse_copy(args);
    }
    if command == "volume" {
        return parse_volume(args);
    }
    if command == "update" {
        return parse_update(args);
    }
    if command == "snapshots" {
        let Some(subcommand) = args.next() else {
            return Ok(Command::Snapshots);
        };
        if subcommand != "rm" || !accepts("snapshots", "rm") {
            return Err(invalid());
        }
        let name = parse_machine(args.by_ref())?;
        return if args.next().is_none() {
            Ok(Command::SnapshotRm(name))
        } else {
            Err(invalid())
        };
    }
    if command == "snapshot" || command == "fork" {
        return parse_checkpoint(command.to_str().ok_or_else(invalid)?, args);
    }
    if command == "rm" {
        let mut machine = args.next().ok_or_else(invalid)?;
        let force = machine == "-f" && accepts("rm", "-f");
        if force {
            machine = args.next().ok_or_else(invalid)?;
        }
        let machine = reference(machine.into_string().map_err(|_| invalid())?)?;
        if args.next().is_some() {
            return Err(invalid());
        }
        return Ok(Command::Rm { machine, force });
    }
    if command == "exec" {
        let (mut stdin, mut tty, mut separator) = (false, false, false);
        let mut machine = None;
        for arg in args.by_ref() {
            let arg = arg.into_string().map_err(|_| invalid())?;
            if !separator && arg == "--" {
                separator = true;
            } else if !separator && arg.starts_with('-') {
                if !interactive("exec", &arg, &mut stdin, &mut tty) {
                    return Err(invalid());
                }
            } else {
                machine = Some(reference(arg)?);
                break;
            }
        }
        let argv = args
            .map(|arg| arg.into_string().map_err(|_| invalid()))
            .collect::<io::Result<Vec<_>>>()?;
        let machine = machine.ok_or_else(invalid)?;
        if argv.is_empty() {
            return Err(invalid());
        }
        return Ok(Command::Exec {
            machine,
            argv,
            stdin,
            tty,
        });
    }
    if command != "run" {
        return Err(invalid());
    }
    let mut stdin = false;
    let mut tty = false;
    let mut network = false;
    let mut remove = false;
    let mut name = None;
    let mut mounts = Vec::new();
    let mut separator = false;
    let mut image = None;
    let mut snapshot = None;
    let mut argv = Vec::new();
    while let Some(arg) = args.next() {
        let arg = arg.into_string().map_err(|_| invalid())?;
        if !separator
            && arg.starts_with("--")
            && arg != "--"
            && !accepts("run", arg.split('=').next().unwrap_or(&arg))
        {
            return Err(invalid());
        }
        if !separator && arg == "--" {
            separator = true;
        } else if !separator && arg == "--network" {
            network = true;
        } else if !separator && arg == "--rm" {
            remove = true;
        } else if !separator && arg == "--name" {
            name = Some(reference(
                args.next()
                    .ok_or_else(invalid)?
                    .into_string()
                    .map_err(|_| invalid())?,
            )?);
        } else if !separator && let Some(value) = arg.strip_prefix("--name=") {
            name = Some(reference(value.to_owned())?);
        } else if !separator && arg == "--snapshot" {
            snapshot = Some(parse_machine(args.by_ref())?);
        } else if !separator && let Some(value) = arg.strip_prefix("--snapshot=") {
            snapshot = Some(reference(value.to_owned())?);
        } else if !separator && arg == "--volume" {
            let value = args
                .next()
                .ok_or_else(invalid)?
                .into_string()
                .map_err(|_| invalid())?;
            mounts.push(parse_mount(&value)?);
        } else if !separator && let Some(value) = arg.strip_prefix("--volume=") {
            mounts.push(parse_mount(value)?);
        } else if !separator && arg.starts_with('-') {
            if !interactive("run", &arg, &mut stdin, &mut tty) {
                return Err(invalid());
            }
        } else if snapshot.is_some() {
            argv.push(arg);
            break;
        } else {
            image = Some(arg);
            break;
        }
    }
    for arg in args {
        argv.push(arg.into_string().map_err(|_| invalid())?);
    }
    if image.is_none() && snapshot.is_none() && (stdin || tty || separator) {
        return Err(invalid());
    }
    Ok(Command::Run {
        image,
        snapshot,
        argv,
        stdin,
        tty,
        network,
        remove,
        name,
        mounts,
    })
}

/// `-i`, `-t` or `-it` (any order); false for anything else.
fn interactive(context: &str, arg: &str, stdin: &mut bool, tty: &mut bool) -> bool {
    if arg.len() < 2
        || !arg[1..].bytes().all(|c| match c {
            b'i' => accepts(context, "-i"),
            b't' => accepts(context, "-t"),
            _ => false,
        })
    {
        return false;
    }
    *stdin |= arg.as_bytes().contains(&b'i');
    *tty |= arg.as_bytes().contains(&b't');
    true
}

fn parse_machine(mut args: impl Iterator<Item = OsString>) -> io::Result<String> {
    reference(
        args.next()
            .ok_or_else(invalid)?
            .into_string()
            .map_err(|_| invalid())?,
    )
}

/// A machine ID or name, or a name to give: never empty (an empty name means none).
fn reference(value: String) -> io::Result<String> {
    if value.is_empty() {
        Err(invalid())
    } else {
        Ok(value)
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid arguments; run `nestlet --help` for usage",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse_str(args: &[&str]) -> io::Result<Command> {
        parse(args.iter().map(OsString::from)).map(|invocation| invocation.command)
    }

    #[test]
    fn host_and_setup_options() {
        let parsed = |args: &[&str]| parse(args.iter().map(OsString::from));
        assert_eq!(
            parsed(&["--host", "/s/host.sock", "ps"]).unwrap(),
            Invocation {
                host: Some("/s/host.sock".into()),
                command: Command::List
            }
        );
        assert_eq!(
            parsed(&["--host=/s/h", "ps"]).unwrap().host,
            Some("/s/h".into())
        );
        assert_eq!(parsed(&["ps"]).unwrap().host, None);
        assert!(parsed(&["--host"]).is_err());
        assert!(parsed(&["ps", "--host", "/s"]).is_err());
        let setup = |args: &[&str]| match parse_str(args).unwrap() {
            Command::Setup(options) => options,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            setup(&["daemon", "install"]),
            InstallOptions {
                user: false,
                assets: None,
                no_units: false,
                linger: false
            }
        );
        assert_eq!(
            setup(&["daemon", "install", "--no-units", "--assets", "/a"]),
            InstallOptions {
                user: false,
                assets: Some("/a".into()),
                no_units: true,
                linger: false
            }
        );
        assert!(setup(&["daemon", "install", "--user", "--linger"]).linger);
        assert!(setup(&["daemon", "install", "--user"]).user);
        assert_eq!(
            setup(&["daemon", "install", "--assets=/b"]).assets,
            Some("/b".into())
        );
        for args in [
            &["setup"][..],
            &["daemon", "install", "--assets"],
            &["daemon", "install", "x"],
            &["daemon", "install", "--bogus"],
        ] {
            assert!(parse_str(args).is_err());
        }
    }
    #[test]
    fn daemon_options_and_help_are_scoped() {
        assert_eq!(
            parse_str(&["daemon"]).unwrap(),
            Command::HelpFor("daemon".into())
        );
        assert_eq!(
            parse_str(&["daemon", "status", "--user", "--verbose"]).unwrap(),
            Command::Daemon {
                action: "status".into(),
                user: true,
                verbose: true,
                follow: false
            }
        );
        assert_eq!(
            parse_str(&["daemon", "logs", "--follow"]).unwrap(),
            Command::Daemon {
                action: "logs".into(),
                user: false,
                verbose: false,
                follow: true
            }
        );
        assert_eq!(
            parse_str(&["daemon", "install", "--help"]).unwrap(),
            Command::HelpFor("daemon install".into())
        );
        for args in [
            &["daemon", "start", "--follow"][..],
            &["daemon", "logs", "--verbose"],
            &["daemon", "status", "--user", "--user"],
        ] {
            assert!(parse_str(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn copy_takes_one_machine_side_and_excludes() {
        let copy = |machine: &str, guest: &str, local: &str, into_machine, exclude: &[&str]| {
            Command::Copy(Transfer {
                machine: machine.into(),
                guest: guest.into(),
                local: local.into(),
                into_machine,
                exclude: exclude.iter().map(|&name| name.to_owned()).collect(),
            })
        };
        assert_eq!(
            parse_str(&[
                "cp",
                "--exclude",
                "node_modules",
                "--exclude=.git",
                ".",
                "box:/app"
            ])
            .unwrap(),
            copy("box", "/app", ".", true, &["node_modules", ".git"])
        );
        assert_eq!(
            parse_str(&["cp", "web:/app/a:b", "./x:/y"]).unwrap(),
            copy("web", "/app/a:b", "./x:/y", false, &[])
        );
        assert_eq!(
            parse_str(&["cp", "--", "-file", "web:/"]).unwrap(),
            copy("web", "/", "-file", true, &[])
        );
        assert_eq!(
            parse_str(&["cp", "--help"]).unwrap(),
            Command::HelpFor("cp".into())
        );
        for args in [
            &["cp"][..],
            &["cp", "a"],
            &["cp", "a", "b"],
            &["cp", "a:/x", "b:/y"],
            &["cp", "a:x", "b"],
            &["cp", "a", "b:/x", "c"],
            &["cp", "-r", "a", "b:/x"],
            &["cp", "--exclude", "a/b", "a", "b:/x"],
            &["cp", "--exclude", "", "a", "b:/x"],
            &["cp", "a", "b:/x", "--exclude"],
            &["cp", "", "b:/x"],
        ] {
            assert!(parse_str(args).is_err(), "{args:?}");
        }
        assert_eq!(remote(OsStr::new("C:/dir"), true), None);
        assert_eq!(remote(OsStr::new("c:\\dir"), true), None);
        assert_eq!(remote(OsStr::new("C:/dir"), false), Some(("C", "/dir")));
        assert_eq!(remote(OsStr::new("db:/dir"), true), Some(("db", "/dir")));
        assert_eq!(remote(OsStr::new("..\\a:/x"), true), None);
    }

    #[test]
    fn volume_create_takes_a_name_and_an_optional_path() {
        let create = |name: &str, path: Option<&str>| Command::VolumeCreate {
            name: name.into(),
            path: path.map(Into::into),
        };
        assert_eq!(
            parse_str(&["volume", "create", "data"]).unwrap(),
            create("data", None)
        );
        assert_eq!(
            parse_str(&["volume", "create", "data", "--path", "/srv/data"]).unwrap(),
            create("data", Some("/srv/data"))
        );
        assert_eq!(
            parse_str(&["volume", "create", "data", "--path=/srv/data"]).unwrap(),
            create("data", Some("/srv/data"))
        );
        for args in [
            &["volume", "create"][..],
            &["volume", "create", ""],
            &["volume", "make", "data"],
            &["volume", "create", "data", "--path"],
            &["volume", "create", "data", "--path", ""],
            &["volume", "create", "data", "/srv/data"],
            &["volume", "create", "data", "--path", "/a", "--path", "/b"],
            &["volume", "create", "data", "--size", "1"],
        ] {
            assert!(parse_str(args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn volume_open_and_rm_take_only_a_name() {
        assert_eq!(
            parse_str(&["volume", "open", "data"]).unwrap(),
            Command::VolumeOpen("data".into())
        );
        assert_eq!(
            parse_str(&["volume", "rm", "data"]).unwrap(),
            Command::VolumeRm("data".into())
        );
        for args in [&["volume", "rm"][..], &["volume", "open", "a", "b"]] {
            assert!(parse_str(args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn run_mounts_state_access_and_guest_owner() {
        let mounts = |args: &[&str]| match parse_str(args).unwrap() {
            Command::Run { mounts, .. } => mounts,
            other => panic!("{other:?}"),
        };
        let mount = |volume: &str, path: &str, read_only, uid, gid| Mount {
            volume: volume.into(),
            path: path.into(),
            read_only,
            guest_uid: uid,
            guest_gid: gid,
        };
        assert_eq!(
            mounts(&[
                "run",
                "--volume",
                "data:/data",
                "--volume=seed:/seed:ro,uid=1000,gid=1001",
                "alpine"
            ]),
            vec![
                mount("data", "/data", false, None, None),
                mount("seed", "/seed", true, Some(1000), Some(1001)),
            ]
        );
        assert_eq!(
            mounts(&["run", "--volume", "d:/d:rw", "alpine"]),
            vec![mount("d", "/d", false, None, None)]
        );
        // After the image they belong to the command.
        assert!(mounts(&["run", "alpine", "--volume", "d:/d"]).is_empty());
        for bad in ["d", ":/d", "d:", "d:/d:bogus", "d:/d:uid=-1", "d:/d:uid=x"] {
            assert!(
                parse_str(&["run", "--volume", bad, "alpine"]).is_err(),
                "{bad}"
            );
        }
        assert!(parse_str(&["run", "--volume"]).is_err());
    }
    #[test]
    fn snapshot_and_fork_take_an_explicit_volume_mode() {
        assert_eq!(
            parse_str(&["snapshot", "m", "s", "--volume-mode", "copy"]).unwrap(),
            Command::Snapshot {
                machine: "m".into(),
                name: "s".into(),
                memory: false,
                volume_mode: Some(VolumeMode::Copy)
            }
        );
        assert_eq!(
            parse_str(&["fork", "m", "--name", "c", "--volume-mode=shared"]).unwrap(),
            Command::Fork {
                machine: "m".into(),
                name: Some("c".into()),
                volume_mode: Some(VolumeMode::Shared)
            }
        );
        assert_eq!(
            parse_str(&["fork", "m"]).unwrap(),
            Command::Fork {
                machine: "m".into(),
                name: None,
                volume_mode: None
            }
        );
        for args in [
            &["snapshot", "m"][..],
            &["snapshot", "m", "s", "--volume-mode", "both"],
            &["snapshot", "m", "s", "--volume-mode"],
            &["snapshot", "m", "s", "--name", "x"],
            &[
                "fork",
                "m",
                "--volume-mode",
                "copy",
                "--volume-mode",
                "copy",
            ],
            &["fork", "m", "extra"],
            &["fork", "m", "--memory"],
            &["snapshots", "rm"],
            &["snapshots", "rm", "a", "b"],
            &["snapshots", "ready"],
        ] {
            assert!(parse_str(args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn snapshots_are_saved_listed_removed_and_run() {
        let saved = |args: &[&str]| match parse_str(args).unwrap() {
            Command::Snapshot { memory, .. } => memory,
            other => panic!("{other:?}"),
        };
        assert!(!saved(&["snapshot", "m", "s"]));
        assert!(saved(&["snapshot", "m", "s", "--memory"]));
        assert_eq!(parse_str(&["snapshots"]).unwrap(), Command::Snapshots);
        assert_eq!(
            parse_str(&["snapshots", "rm", "s"]).unwrap(),
            Command::SnapshotRm("s".into())
        );
        let run = |args: &[&str]| match parse_str(args).unwrap() {
            Command::Run {
                image,
                snapshot,
                argv,
                tty,
                ..
            } => (image, snapshot, argv, tty),
            other => panic!("{other:?}"),
        };
        let ready = || Some("ready".to_owned());
        // The first word after the options is the command: the snapshot is the source.
        assert_eq!(
            run(&["run", "--snapshot", "ready", "alpine", "--rm"]),
            (None, ready(), vec!["alpine".into(), "--rm".into()], false)
        );
        assert_eq!(
            run(&["run", "-it", "--snapshot=ready"]),
            (None, ready(), vec![], true)
        );
        // After an image it belongs to the command.
        assert_eq!(
            run(&["run", "alpine", "--snapshot", "ready"]).0,
            Some("alpine".into())
        );
        assert!(parse_str(&["run", "--snapshot"]).is_err());
    }
    #[test]
    fn run_rm_and_name() {
        let run = |remove, name: Option<&str>, image: Option<&str>| Command::Run {
            image: image.map(Into::into),
            snapshot: None,
            argv: vec![],
            stdin: false,
            tty: false,
            network: false,
            remove,
            name: name.map(Into::into),
            mounts: vec![],
        };
        assert_eq!(
            parse_str(&["run", "--rm", "--name", "web", "alpine"]).unwrap(),
            run(true, Some("web"), Some("alpine"))
        );
        assert_eq!(
            parse_str(&["run", "--name=web", "alpine"]).unwrap(),
            run(false, Some("web"), Some("alpine"))
        );
        assert_eq!(parse_str(&["run", "--rm"]).unwrap(), run(true, None, None));
        // After the image they belong to the command.
        assert_eq!(
            parse_str(&["run", "alpine", "--rm"]).unwrap(),
            Command::Run {
                image: Some("alpine".into()),
                snapshot: None,
                argv: vec!["--rm".into()],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
        for args in [
            &["run", "--name"][..],
            &["run", "--name", "", "alpine"],
            &["run", "--name=", "alpine"],
        ] {
            assert!(parse_str(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn exec_stop_start_rm() {
        assert_eq!(
            parse_str(&["exec", "-it", "web", "/bin/sh", "-c", "x"]).unwrap(),
            Command::Exec {
                machine: "web".into(),
                argv: vec!["/bin/sh".into(), "-c".into(), "x".into()],
                stdin: true,
                tty: true,
            }
        );
        assert_eq!(
            parse_str(&["exec", "--", "-odd", "ls"]).unwrap(),
            Command::Exec {
                machine: "-odd".into(),
                argv: vec!["ls".into()],
                stdin: false,
                tty: false,
            }
        );
        assert_eq!(
            parse_str(&["stop", "web"]).unwrap(),
            Command::Stop("web".into())
        );
        assert_eq!(
            parse_str(&["start", "web"]).unwrap(),
            Command::Start("web".into())
        );
        assert_eq!(
            parse_str(&["rm", "web"]).unwrap(),
            Command::Rm {
                machine: "web".into(),
                force: false
            }
        );
        assert_eq!(
            parse_str(&["rm", "-f", "web"]).unwrap(),
            Command::Rm {
                machine: "web".into(),
                force: true
            }
        );
        for args in [
            &["exec"][..],
            &["exec", "web"],
            &["exec", "-it", "web"],
            &["exec", "-d", "web", "ls"],
            &["exec", "", "ls"],
            &["stop"],
            &["stop", "a", "b"],
            &["stop", ""],
            &["start"],
            &["start", "a", "b"],
            &["rm"],
            &["rm", "-f"],
            &["rm", "-f", "a", "b"],
            &["rm", "a", "-f"],
        ] {
            assert!(parse_str(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn docker_order_and_flags() {
        assert_eq!(
            parse_str(&["run", "-it", "image", "-p", "--", "x"]).unwrap(),
            Command::Run {
                image: Some("image".into()),
                snapshot: None,
                argv: vec!["-p".into(), "--".into(), "x".into()],
                stdin: true,
                tty: true,
                network: false,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
        assert_eq!(
            parse_str(&["run", "--", "-image"]).unwrap(),
            Command::Run {
                image: Some("-image".into()),
                snapshot: None,
                argv: vec![],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
        assert_eq!(
            parse_str(&["run", "-it", "--network", "debian", "/bin/sh"]).unwrap(),
            Command::Run {
                image: Some("debian".into()),
                snapshot: None,
                argv: vec!["/bin/sh".into()],
                stdin: true,
                tty: true,
                network: true,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
        assert_eq!(
            parse_str(&["run", "--network"]).unwrap(),
            Command::Run {
                image: None,
                snapshot: None,
                argv: vec![],
                stdin: false,
                tty: false,
                network: true,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
        assert_eq!(
            parse_str(&["run", "image", "--network", "--"]).unwrap(),
            Command::Run {
                image: Some("image".into()),
                snapshot: None,
                argv: vec!["--network".into(), "--".into()],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
        assert_eq!(
            parse_str(&["run", "--", "--network"]).unwrap(),
            Command::Run {
                image: Some("--network".into()),
                snapshot: None,
                argv: vec![],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
        for args in [
            &["run", "-d"][..],
            &["run", "-i"],
            &["run", "-i", "--network"],
            &["run", "--network", "--"],
            &["run", "--"],
            &["ps", "extra"],
        ] {
            assert!(parse_str(args).is_err());
        }
        assert_eq!(
            parse_str(&["run"]).unwrap(),
            Command::Run {
                image: None,
                snapshot: None,
                argv: vec![],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
                mounts: vec![],
            }
        );
    }
}
