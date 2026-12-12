use std::{ffi::OsString, io};

#[derive(Debug, PartialEq)]
pub(super) enum Command {
    Help,
    List,
    Run {
        image: Option<String>,
        argv: Vec<String>,
        stdin: bool,
        tty: bool,
        network: bool,
    },
}

pub(super) fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Command> {
    let mut args = args.into_iter();
    let Some(command) = args.next() else {
        return Ok(Command::Help);
    };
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
        "usage: nestlet run [-i|-t|-it] [--network] IMAGE [COMMAND [ARG...]] | nestlet run [--network] | nestlet ps | nestlet list | nestlet help",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse_str(args: &[&str]) -> io::Result<Command> {
        parse(args.iter().map(OsString::from))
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
