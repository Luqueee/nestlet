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
        assets: None,
        no_units: false,
        linger: false,
    };
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--no-units") => options.no_units = true,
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
    if command != "run" {
        return Err(invalid());
    }
    let mut stdin = false;
    let mut tty = false;
    let mut network = false;
    let mut separator = false;
    let mut image = None;
    for arg in args.by_ref() {
        let arg = arg.into_string().map_err(|_| invalid())?;
        if !separator && arg == "--" {
            separator = true;
        } else if !separator && arg == "--network" {
            network = true;
        } else if !separator && arg.starts_with('-') {
            if arg.len() < 2 || !arg[1..].bytes().all(|c| c == b'i' || c == b't') {
                return Err(invalid());
            }
            stdin |= arg.as_bytes().contains(&b'i');
            tty |= arg.as_bytes().contains(&b't');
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
    })
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: nestlet [--host SOCKET] run [-i|-t|-it] [--network] IMAGE [COMMAND [ARG...]] | run [--network] | ps | list | setup [--assets DIR] [--no-units] [--linger] | help",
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
                assets: None,
                no_units: false,
                linger: false
            }
        );
        assert_eq!(
            setup(&["setup", "--no-units", "--assets", "/a"]),
            setup::Options {
                assets: Some("/a".into()),
                no_units: true,
                linger: false
            }
        );
        assert!(setup(&["setup", "--linger"]).linger);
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
    fn docker_order_and_flags() {
        assert_eq!(
            parse_str(&["run", "-it", "image", "-p", "--", "x"]).unwrap(),
            Command::Run {
                image: Some("image".into()),
                argv: vec!["-p".into(), "--".into(), "x".into()],
                stdin: true,
                tty: true,
                network: false
            }
        );
        assert_eq!(
            parse_str(&["run", "--", "-image"]).unwrap(),
            Command::Run {
                image: Some("-image".into()),
                argv: vec![],
                stdin: false,
                tty: false,
                network: false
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
                network: false
            }
        );
    }
}
