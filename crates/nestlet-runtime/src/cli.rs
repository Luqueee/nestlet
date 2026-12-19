use std::{
    env,
    error::Error,
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

use hyper_util::rt::TokioIo;
use tokio::net::UnixStream;
use tonic::transport::Endpoint;

use crate::{host_grpc::machines::wire, install};

mod args;
mod assets;
#[cfg(test)]
mod boundary;
mod client;
mod foreground;
mod setup;
mod terminal;

const TIMEOUT: Duration = Duration::from_secs(5);
/// A socket-activated host starts on the first connection, so the handshake may wait for it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const USAGE: &str = "Usage: nestlet run [-i|-t|-it] [--network] IMAGE [COMMAND [ARG...]]\n       nestlet run [--network]   (alpine, /bin/sh)\n       nestlet ps | list\n       nestlet setup [--assets DIR] [--no-units] [--linger]\n       nestlet help\n\nGlobal option, before the command: --host SOCKET (default: $NESTLET_HOST, else $XDG_RUNTIME_DIR/nestlet/host.sock).\nFirst use: `nestlet setup` installs the guest assets and the user service.";
/// What a bare `nestlet run` opens.
const DEFAULT_IMAGE: &str = "alpine";
const DEFAULT_SHELL: &str = "/bin/sh";

fn error(message: impl Into<Box<dyn Error + Send + Sync>>) -> io::Error {
    io::Error::other(message)
}

/// The host socket: `--host`, else `NESTLET_HOST`, else the standard path.
fn host_socket(flag: Option<PathBuf>) -> io::Result<PathBuf> {
    match flag.or_else(|| {
        env::var_os("NESTLET_HOST")
            .filter(|v| !v.is_empty())
            .map(Into::into)
    }) {
        Some(path) => Ok(path),
        None => install::default_socket(),
    }
}

/// Nothing answers at `socket`: say how to get a host.
fn no_host(socket: &Path) -> io::Error {
    error(format!(
        "no host answers at {}: run `nestlet setup` to install the user service, or start `nestlet-host` in a terminal (if the service is installed, see `journalctl --user -u nestlet.service`)",
        socket.display()
    ))
}

fn valid_argv(argv: &[String]) -> bool {
    argv.first().is_some_and(|s| !s.is_empty()) && argv.iter().all(|s| !s.contains('\0'))
}

async fn connect(socket: &Path) -> Result<client::Client, Box<dyn Error>> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute() && socket.file_name().is_some())
        .ok_or_else(|| error("invalid host socket path: it must be absolute"))?;
    let owner = rustix::process::geteuid().as_raw();
    let parent = fs::symlink_metadata(dir).map_err(|_| no_host(socket))?;
    let file = fs::symlink_metadata(socket).map_err(|_| no_host(socket))?;
    if !parent.is_dir()
        || parent.uid() != owner
        || parent.mode() & 0o7777 != 0o700
        || !file.file_type().is_socket()
        || file.uid() != owner
        || file.mode() & 0o7777 != 0o600
    {
        return Err(error(format!(
            "host socket {} must be private and owned by this user (directory mode 0700, socket mode 0600)",
            socket.display()
        ))
        .into());
    }
    let path = socket.to_owned();
    let channel = tokio::time::timeout(
        CONNECT_TIMEOUT,
        Endpoint::from_static("http://[::]:50051").connect_with_connector(tower::service_fn(
            move |_| {
                let path = path.clone();
                async move { UnixStream::connect(path).await.map(TokioIo::new) }
            },
        )),
    )
    .await
    .map_err(|_| error("host connection timed out"))?
    .map_err(|_| no_host(socket))?;
    Ok(client::Client::new(channel))
}

/// A random (version 4) UUID in its canonical lowercase form, from the operating
/// system's entropy source.
fn random_uuid() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // The libc crate has no getentropy for musl; getrandom(2) reads 16 bytes atomically.
    // SAFETY: the pointer and length describe `bytes`, which is writable.
    #[cfg(target_os = "linux")]
    let failed = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) } != 16;
    // SAFETY: as above.
    #[cfg(not(target_os = "linux"))]
    let failed = unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0;
    if failed {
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
    let image = if machine.image_reference.is_empty() {
        // `sha256:` and 12 hex digits; shorter or odd values pass through whole.
        let digest = &machine.image_digest;
        digest.get(..19).unwrap_or(digest)
    } else {
        &machine.image_reference
    };
    Some(format!(
        "{}\t{}\t{}",
        safe(&machine.machine_id),
        safe(image),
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

/// Run the local foreground CLI. It never spawns a host (systemd may activate one when the CLI
/// connects) and reads no configuration file.
pub async fn cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<u8, Box<dyn Error>> {
    let args::Invocation { host, command } = args::parse(args)?;
    let socket = match command {
        args::Command::Help => {
            println!("{USAGE}");
            return Ok(0);
        }
        args::Command::Setup(options) => return setup::run(options).await,
        _ => host_socket(host)?,
    };
    // A host that died while starting leaves its cause next to the socket.
    serve(command, socket.clone()).await.map_err(|failure| {
        match install::read_start_error(&install::start_error_file(&socket)) {
            Some(cause) => {
                error(format!("{failure}\nthe host's last start failed: {cause}")).into()
            }
            None => failure,
        }
    })
}

async fn serve(command: args::Command, socket: PathBuf) -> Result<u8, Box<dyn Error>> {
    match command {
        args::Command::Help | args::Command::Setup(_) => unreachable!(),
        args::Command::List => {
            let mut client = connect(&socket).await?;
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
                    argv = vec![DEFAULT_SHELL.to_owned()];
                    DEFAULT_IMAGE.to_owned()
                }
            };
            if image.is_empty() || image.len() > 128 {
                return Err(error("invalid image reference").into());
            }
            // An empty command is resolved by the run from the image's defaults, once pulled.
            if !argv.is_empty() && !valid_argv(&argv) {
                return Err(error("command must have a valid executable and arguments").into());
            }
            let request_id = random_uuid().map_err(|_| error("cannot generate machine ID"))?;
            let client = connect(&socket).await?;
            foreground::run(
                client,
                foreground::Start {
                    request_id,
                    image,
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
    fn inventory_shows_the_requested_reference_else_a_short_digest() {
        let row = |reference: &str| {
            inventory_row(&wire::Machine {
                machine_id: "m".into(),
                image_reference: reference.into(),
                image_digest: format!("sha256:{}", "ab".repeat(32)),
                state: wire::MachineState::Running as i32,
                ..Default::default()
            })
            .unwrap()
        };
        assert_eq!(row("alpine:3.20"), "m\talpine:3.20\trunning");
        assert_eq!(row(""), "m\tsha256:abababababab\trunning");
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
