use std::{ffi::OsString, io, path::PathBuf};

use super::setup;

/// A parsed command line: the host to talk to (`--host`, before the command) and the command.
#[derive(Debug, PartialEq)]
pub(super) struct Invocation {
    pub host: Option<PathBuf>,
    pub command: Command,
}

#[derive(Debug, PartialEq)]
pub(super) enum Command {
    Help,
    List,
    Setup(setup::Options),
    Run {
        image: Option<String>,
        argv: Vec<String>,
        stdin: bool,
        tty: bool,
        network: bool,
        remove: bool,
        name: Option<String>,
    },
    Exec {
        machine: String,
        argv: Vec<String>,
        stdin: bool,
        tty: bool,
    },
    Stop(String),
    Start(String),
    Rm {
        machine: String,
        force: bool,
    },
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
    let mut options = setup::Options {
        user: false,
        assets: None,
        no_units: false,
        linger: false,
    };
    while let Some(arg) = args.next() {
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

fn parse_command(args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut args = args;
    let Some(command) = args.next() else {
        return Ok(Command::Help);
    };
    if command == "setup" {
        return parse_setup(args);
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
    if command == "rm" {
        let mut machine = args.next().ok_or_else(invalid)?;
        let force = machine == "-f";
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
                if !interactive(&arg, &mut stdin, &mut tty) {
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
    let mut separator = false;
    let mut image = None;
    while let Some(arg) = args.next() {
        let arg = arg.into_string().map_err(|_| invalid())?;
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
        } else if !separator && arg.starts_with('-') {
            if !interactive(&arg, &mut stdin, &mut tty) {
                return Err(invalid());
            }
        } else {
            image = Some(arg);
            break;
        }
    }
    let argv = args
        .map(|arg| arg.into_string().map_err(|_| invalid()))
        .collect::<io::Result<Vec<_>>>()?;
    if image.is_none() && (stdin || tty || separator) {
        return Err(invalid());
    }
    Ok(Command::Run {
        image,
        argv,
        stdin,
        tty,
        network,
        remove,
        name,
    })
}

/// `-i`, `-t` or `-it` (any order); false for anything else.
fn interactive(arg: &str, stdin: &mut bool, tty: &mut bool) -> bool {
    if arg.len() < 2 || !arg[1..].bytes().all(|c| c == b'i' || c == b't') {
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
        "usage: nestlet [--host SOCKET] run [-i|-t|-it] [--rm] [--name NAME] [--network] IMAGE [COMMAND [ARG...]] | run [--rm] [--name NAME] [--network] | exec [-i|-t|-it] MACHINE COMMAND [ARG...] | stop MACHINE | start MACHINE | rm [-f] MACHINE | ps | list | setup [--assets DIR] [--no-units] [--linger] | help",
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
            setup(&["setup"]),
            setup::Options {
                user: false,
                assets: None,
                no_units: false,
                linger: false
            }
        );
        assert_eq!(
            setup(&["setup", "--no-units", "--assets", "/a"]),
            setup::Options {
                user: false,
                assets: Some("/a".into()),
                no_units: true,
                linger: false
            }
        );
        assert!(setup(&["setup", "--user", "--linger"]).linger);
        assert!(setup(&["setup", "--user"]).user);
        assert_eq!(setup(&["setup", "--assets=/b"]).assets, Some("/b".into()));
        for args in [
            &["setup", "--assets"][..],
            &["setup", "x"],
            &["setup", "--bogus"],
        ] {
            assert!(parse_str(args).is_err());
        }
    }
    #[test]
    fn run_rm_and_name() {
        let run = |remove, name: Option<&str>, image: Option<&str>| Command::Run {
            image: image.map(Into::into),
            argv: vec![],
            stdin: false,
            tty: false,
            network: false,
            remove,
            name: name.map(Into::into),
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
                argv: vec!["--rm".into()],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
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
                argv: vec!["-p".into(), "--".into(), "x".into()],
                stdin: true,
                tty: true,
                network: false,
                remove: false,
                name: None,
            }
        );
        assert_eq!(
            parse_str(&["run", "--", "-image"]).unwrap(),
            Command::Run {
                image: Some("-image".into()),
                argv: vec![],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
            }
        );
        assert_eq!(
            parse_str(&["run", "-it", "--network", "debian", "/bin/sh"]).unwrap(),
            Command::Run {
                image: Some("debian".into()),
                argv: vec!["/bin/sh".into()],
                stdin: true,
                tty: true,
                network: true,
                remove: false,
                name: None,
            }
        );
        assert_eq!(
            parse_str(&["run", "--network"]).unwrap(),
            Command::Run {
                image: None,
                argv: vec![],
                stdin: false,
                tty: false,
                network: true,
                remove: false,
                name: None,
            }
        );
        assert_eq!(
            parse_str(&["run", "image", "--network", "--"]).unwrap(),
            Command::Run {
                image: Some("image".into()),
                argv: vec!["--network".into(), "--".into()],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
            }
        );
        assert_eq!(
            parse_str(&["run", "--", "--network"]).unwrap(),
            Command::Run {
                image: Some("--network".into()),
                argv: vec![],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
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
                argv: vec![],
                stdin: false,
                tty: false,
                network: false,
                remove: false,
                name: None,
            }
        );
    }
}
