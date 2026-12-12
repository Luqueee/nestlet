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
    let mut options = false;
    let mut separator = false;
    let mut image = None;
    for arg in args.by_ref() {
        let arg = arg.into_string().map_err(|_| invalid())?;
        if !separator && arg == "--" {
            options = true;
            separator = true;
        } else if !separator && arg.starts_with('-') {
            options = true;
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
    if image.is_none() && options {
        return Err(invalid());
    }
    Ok(Command::Run {
        image,
        argv,
        stdin,
        tty,
    })
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: nestlet run [-i|-t|-it] IMAGE [COMMAND [ARG...]] | nestlet ps | nestlet list | nestlet help",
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
                tty: true
            }
        );
        assert_eq!(
            parse_str(&["run", "--", "-image"]).unwrap(),
            Command::Run {
                image: Some("-image".into()),
                argv: vec![],
                stdin: false,
                tty: false
            }
        );
        for args in [
            &["run", "-d"][..],
            &["run", "-i"],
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
                tty: false
            }
        );
    }
}
