use std::{
    env,
    error::Error,
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

use hyper_util::rt::TokioIo;
use nestlet_images::{GuestArch, image_metadata};
use tokio::net::UnixStream;
use tonic::transport::Endpoint;

use crate::{
    host::default_argv,
    host_grpc::{Config, machines::wire},
};

mod args;
mod client;
mod foreground;
mod terminal;

const TIMEOUT: Duration = Duration::from_secs(5);
const USAGE: &str = "Usage: nestlet run [-i|-t|-it] [--network] IMAGE [COMMAND [ARG...]]\n       nestlet run [--network]\n       nestlet ps | list\n       nestlet help";

fn error(message: &'static str) -> io::Error {
    io::Error::other(message)
}

fn config_path() -> io::Result<PathBuf> {
    if let Some(path) = env::var_os("NESTLET_CONFIG") {
        return Ok(path.into());
    }
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty() && Path::new(p).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|p| !p.is_empty())
                .map(|p| PathBuf::from(p).join(".config"))
        })
        .ok_or_else(|| error("cannot locate host configuration"))?;
    Ok(base.join("nestlet/host.json"))
}

async fn connect(socket: &Path) -> Result<client::Client, Box<dyn Error>> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute() && socket.file_name().is_some())
        .ok_or_else(|| error("invalid host socket path"))?;
    let owner = rustix::process::geteuid().as_raw();
    let parent = fs::symlink_metadata(dir).map_err(|_| error("host socket unavailable"))?;
    let file = fs::symlink_metadata(socket).map_err(|_| error("host socket unavailable"))?;
    if !parent.is_dir()
        || parent.uid() != owner
        || parent.mode() & 0o7777 != 0o700
        || !file.file_type().is_socket()
        || file.uid() != owner
        || file.mode() & 0o7777 != 0o600
    {
        return Err(error("host socket must be private and owned by this user").into());
    }
    let path = socket.to_owned();
    let channel = tokio::time::timeout(
        TIMEOUT,
        Endpoint::from_static("http://[::]:50051").connect_with_connector(tower::service_fn(
            move |_| {
                let path = path.clone();
                async move { UnixStream::connect(path).await.map(TokioIo::new) }
            },
        )),
    )
    .await
    .map_err(|_| error("host connection timed out"))?
    .map_err(|_| error("host connection failed"))?;
    Ok(client::Client::new(channel))
}

/// A random (version 4) UUID in its canonical lowercase form, from the operating
/// system's entropy source.
fn random_uuid() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: the pointer and length describe `bytes`, which is writable.
    if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex = |range: std::ops::Range<usize>| {
        bytes[range]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    Ok(format!(
        "{}-{}-{}-{}-{}",
        hex(0..4),
        hex(4..6),
        hex(6..8),
        hex(8..10),
        hex(10..16)
    ))
}

fn terminal_env(
    tty: bool,
    term: Option<std::ffi::OsString>,
) -> std::collections::HashMap<String, String> {
    let mut env = std::collections::HashMap::new();
    if tty {
        let term = term
            .and_then(|value| value.into_string().ok())
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 128
                    && value.as_bytes()[0].is_ascii_alphanumeric()
                    && value.bytes().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'+')
                    })
            })
            .unwrap_or_else(|| "xterm".to_owned());
        env.insert("TERM".to_owned(), term);
    }
    env
}

/// The inventory line of a machine; a destroyed one is gone, as a released workspace was.
fn inventory_row(machine: &wire::Machine) -> Option<String> {
    let state = match wire::MachineState::try_from(machine.state) {
        Ok(wire::MachineState::Running) => "running",
        Ok(wire::MachineState::Stopped) => "stopped",
        Ok(wire::MachineState::Destroyed) => return None,
        Ok(wire::MachineState::CleanupFailed) => "cleanup_failed",
        _ => "unknown",
    };
    Some(format!(
        "{}\t{}\t{}",
        safe(&machine.machine_id),
        safe(&machine.image_digest),
        state
    ))
}

fn safe(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for c in value.chars() {
        if c.is_control() {
            write!(result, "{}", c.escape_default()).expect("writing to a string cannot fail");
        } else {
            result.push(c);
        }
    }
    result
}

/// Run the local foreground CLI without starting a host.
pub async fn cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<u8, Box<dyn Error>> {
    let command = args::parse(args)?;
    if command == args::Command::Help {
        println!("{USAGE}");
        return Ok(0);
    }
    let config =
        Config::load(&config_path()?).map_err(|_| error("cannot read valid host configuration"))?;
    match command {
        args::Command::Help => unreachable!(),
        args::Command::List => {
            let mut client = connect(&config.socket).await?;
            let response = tokio::time::timeout(TIMEOUT, client.list())
                .await
                .map_err(|_| error("host inventory timed out"))?
                .map_err(|_| error("host inventory failed"))?;
            println!("MACHINE ID\tIMAGE\tSTATE");
            for row in response.machines.iter().filter_map(inventory_row) {
                println!("{row}");
            }
            Ok(0)
        }
        args::Command::Run {
            image,
            mut argv,
            mut stdin,
            mut tty,
            network,
        } => {
            let image = match image {
                Some(image) => image,
                None => {
                    stdin = true;
                    tty = true;
                    argv = config
                        .default_shell
                        .ok_or_else(|| error("default shell is not configured"))?;
                    if argv.first().is_none_or(|s| s.is_empty()) {
                        return Err(error("default shell must have an executable").into());
                    }
                    config
                        .default_image
                        .ok_or_else(|| error("default image is not configured"))?
                }
            };
            if image.is_empty() || image.len() > 128 {
                return Err(error("invalid image ID").into());
            }
            let layout = config
                .images
                .get(&image)
                .filter(|path| path.is_absolute())
                .ok_or_else(|| error("image is not in the local catalog"))?;
            if argv.is_empty() {
                let metadata = image_metadata(layout, GuestArch::native())
                    .map_err(|_| error("cannot read valid local image metadata"))?;
                argv = default_argv(&metadata.config)
                    .ok_or_else(|| error("image has no executable default command"))?;
            }
            if argv.first().is_none_or(|s| s.is_empty()) || argv.iter().any(|s| s.contains('\0')) {
                return Err(error("command must have a valid executable and arguments").into());
            }
            let request_id = random_uuid().map_err(|_| error("cannot generate machine ID"))?;
            let client = connect(&config.socket).await?;
            foreground::run(
                client,
                foreground::Start {
                    request_id,
                    image_id: image,
                    argv,
                    env: terminal_env(tty, if tty { env::var_os("TERM") } else { None }),
                    stdin,
                    network,
                },
                tty,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_environment_is_limited_to_pty_and_valid_term() {
        use std::os::unix::ffi::OsStringExt;

        assert_eq!(
            terminal_env(false, Some("screen".into())),
            Default::default()
        );
        assert_eq!(
            terminal_env(true, Some("xterm-256color".into()))["TERM"],
            "xterm-256color"
        );
        for term in [
            None,
            Some("".into()),
            Some("../bad".into()),
            Some("bad\nterm".into()),
            Some("a".repeat(129).into()),
            Some(std::ffi::OsString::from_vec(vec![0xff])),
        ] {
            assert_eq!(terminal_env(true, term)["TERM"], "xterm");
        }
    }

    #[test]
    fn request_ids_are_distinct_random_version_4_uuids() {
        let ids: Vec<_> = (0..8).map(|_| random_uuid().unwrap()).collect();
        for id in &ids {
            let parts: Vec<_> = id.split('-').map(str::len).collect();
            assert_eq!(parts, [8, 4, 4, 4, 12], "{id}");
            assert!(
                id.bytes()
                    .all(|b| b == b'-' || b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            assert_eq!(id.as_bytes()[14], b'4', "{id}");
            assert!(b"89ab".contains(&id.as_bytes()[19]), "{id}");
        }
        let unique: std::collections::BTreeSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn inventory_fields_cannot_inject_terminal_controls() {
        assert_eq!(safe("image\u{1b}[2J\nnext"), "image\\u{1b}[2J\\nnext");
        let machine = wire::Machine {
            machine_id: "id\n".into(),
            image_digest: "sha256:\u{1b}x".into(),
            state: wire::MachineState::Running as i32,
            ..Default::default()
        };
        assert_eq!(
            inventory_row(&machine).unwrap(),
            "id\\n\tsha256:\\u{1b}x\trunning"
        );
    }

    #[test]
    fn inventory_names_states_and_omits_destroyed_machines() {
        let row = |state: wire::MachineState| {
            inventory_row(&wire::Machine {
                state: state as i32,
                ..Default::default()
            })
        };
        assert_eq!(row(wire::MachineState::Stopped).unwrap(), "\t\tstopped");
        assert_eq!(
            row(wire::MachineState::CleanupFailed).unwrap(),
            "\t\tcleanup_failed"
        );
        assert_eq!(row(wire::MachineState::Unspecified).unwrap(), "\t\tunknown");
        assert_eq!(row(wire::MachineState::Destroyed), None);
    }
}
