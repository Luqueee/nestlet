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
pub(crate) mod assets;
#[cfg(test)]
mod boundary;
mod client;
mod foreground;
mod setup;
mod terminal;

const TIMEOUT: Duration = Duration::from_secs(5);
/// A socket-activated host starts on the first connection, so the handshake may wait for it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const USAGE: &str = "Usage: nestlet run [-i|-t|-it] [--rm] [--name NAME] [--network] [--volume NAME:GUEST_PATH[:ro|rw,uid=N,gid=N]]... IMAGE [COMMAND [ARG...]]\n       nestlet run [--rm] [--name NAME] [--network]   (alpine, /bin/sh)\n       nestlet exec [-i|-t|-it] MACHINE COMMAND [ARG...]\n       nestlet stop MACHINE\n       nestlet start MACHINE\n       nestlet rm [-f] MACHINE\n       nestlet volume create NAME [--path DIR] | volume open NAME | volume rm NAME\n       nestlet snapshot MACHINE NAME [--volume-mode shared|copy]\n       nestlet fork MACHINE [--name NAME] [--volume-mode shared|copy]\n       nestlet ps | list\n       nestlet setup [--user] [--assets DIR] [--no-units] [--linger]\n       nestlet help\n\nGlobal option, before the command: --host SOCKET (default: $NESTLET_HOST, else the system host at /run/nestlet/host.sock, else $XDG_RUNTIME_DIR/nestlet/host.sock).\n`run` leaves its machine running unless --rm is given; MACHINE is an ID or a name.\n`volume create` registers the host directory DIR under NAME, or creates a managed directory without --path; `volume create` and `volume open` print the name, the directory's host path and whether a machine has it mounted; `volume rm` only unregisters it and never deletes the directory. `--volume` mounts a volume read-write (or `ro`) with the guest-visible owner `uid=N,gid=N` (default 0:0), and many machines may mount one. A machine with mounts needs `--volume-mode shared` (the same live directories) or `copy` (independent copies) to `snapshot` or `fork`.\nFirst use: `sudo nestlet setup` installs the guest assets and a system host; `nestlet setup --user` a host for your user only (--linger keeps it running after logout).";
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
        None => match system_socket(Path::new(install::SYSTEM_SOCKET), 0)? {
            Some(path) => Ok(path),
            None => install::default_socket(),
        },
    }
}

/// Whether `socket` and its directory may be trusted as a host of `root`: the system socket is
/// mode 0666 by design, so only its owner counts; its directory must not be writable by others.
fn check_system_socket(dir: &fs::Metadata, file: &fs::Metadata, root: u32) -> Result<(), String> {
    if !dir.is_dir() || dir.uid() != root || dir.mode() & 0o022 != 0 {
        return Err("its directory must be owned by root and not writable by others".into());
    }
    if !file.file_type().is_socket() || file.uid() != root {
        return Err("it must be a socket owned by root".into());
    }
    Ok(())
}

/// The system socket when a trusted host answers there; `None` when there is none (or nothing
/// listens on it). A socket that exists but is not trusted is refused with the reason.
fn system_socket(socket: &Path, root: u32) -> io::Result<Option<PathBuf>> {
    let (Some(dir), Ok(file)) = (socket.parent(), fs::symlink_metadata(socket)) else {
        return Ok(None);
    };
    let dir = fs::symlink_metadata(dir)?;
    check_system_socket(&dir, &file, root).map_err(|why| {
        error(format!(
            "refusing the system host socket {}: {why} (use `--host` to name another host, or `nestlet setup --user`)",
            socket.display()
        ))
    })?;
    Ok(std::os::unix::net::UnixStream::connect(socket)
        .is_ok()
        .then(|| socket.to_owned()))
}

/// Nothing answers at `socket`: say how to get a host.
fn no_host(socket: &Path) -> io::Error {
    error(format!(
        "no host answers at {}: run `sudo nestlet setup` (system host) or `nestlet setup --user`, or start `nestlet-host` in a terminal (if the service is installed, see `journalctl --user -u nestlet.service`)",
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
    if socket == Path::new(install::SYSTEM_SOCKET) {
        check_system_socket(&parent, &file, 0)
            .map_err(|why| error(format!("host socket {} refused: {why}", socket.display())))?;
    } else if !parent.is_dir()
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

/// The machine a command names: an exact ID first, else the one live machine with that exact name.
fn pick<'a>(machines: &'a [wire::Machine], reference: &str) -> io::Result<&'a wire::Machine> {
    if let Some(machine) = machines.iter().find(|m| m.machine_id == reference) {
        return Ok(machine);
    }
    let named: Vec<_> = machines
        .iter()
        .filter(|m| m.name == reference && m.state != wire::MachineState::Destroyed as i32)
        .collect();
    match named[..] {
        [machine] => Ok(machine),
        [] => Err(error(format!("no such machine: {}", safe(reference)))),
        _ => Err(error(format!(
            "machine name {} is ambiguous, use one of the IDs: {}",
            safe(reference),
            named
                .iter()
                .map(|m| safe(&m.machine_id))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

async fn resolve(
    client: &mut client::Client,
    reference: &str,
) -> Result<wire::Machine, Box<dyn Error>> {
    let response = tokio::time::timeout(TIMEOUT, client.list())
        .await
        .map_err(|_| error("host inventory timed out"))?
        .map_err(|_| error("host inventory failed"))?;
    Ok(pick(&response.machines, reference)?.clone())
}

/// The host owns the policy of a refusal: its message is the error.
fn refusal(status: &tonic::Status) -> io::Error {
    error(status.message().to_owned())
}

/// `NAME<TAB>HOST PATH<TAB>mounted|unmounted`.
fn volume_row(volume: &wire::Volume) -> String {
    format!(
        "{}\t{}\t{}",
        safe(&volume.name),
        safe(&volume.path),
        if volume.mounted {
            "mounted"
        } else {
            "unmounted"
        }
    )
}

/// An absent mode is sent as unspecified; the host refuses it for a machine with mounts.
fn wire_mode(mode: Option<args::VolumeMode>) -> i32 {
    (match mode {
        None => wire::VolumeCheckpointMode::Unspecified,
        Some(args::VolumeMode::Shared) => wire::VolumeCheckpointMode::Shared,
        Some(args::VolumeMode::Copy) => wire::VolumeCheckpointMode::Copy,
    }) as i32
}

/// A mount always states its access explicitly; the guest owner only when given.
fn mount(mount: args::Mount) -> wire::Mount {
    wire::Mount {
        volume: mount.volume,
        path: mount.path,
        read_only: Some(mount.read_only),
        guest_uid: mount.guest_uid,
        guest_gid: mount.guest_gid,
        ..Default::default()
    }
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
        "{}\t{}\t{}\t{}",
        safe(&machine.machine_id),
        safe(&machine.name),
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
            println!("MACHINE ID\tNAME\tIMAGE\tSTATE");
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
            remove,
            name,
            mounts,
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
                    name: name.unwrap_or_default(),
                    remove,
                    image,
                    argv,
                    env: terminal_env(tty, if tty { env::var_os("TERM") } else { None }),
                    stdin,
                    network,
                    mounts: mounts.into_iter().map(mount).collect(),
                },
                tty,
            )
            .await
        }
        args::Command::Exec {
            machine,
            argv,
            stdin,
            tty,
        } => {
            if !valid_argv(&argv) {
                return Err(error("command must have a valid executable and arguments").into());
            }
            let mut client = connect(&socket).await?;
            let machine = resolve(&mut client, &machine).await?;
            let env = terminal_env(tty, if tty { env::var_os("TERM") } else { None });
            foreground::exec(client, machine.machine_id, argv, env, stdin, tty).await
        }
        args::Command::Stop(reference) => {
            let mut client = connect(&socket).await?;
            let machine = resolve(&mut client, &reference).await?;
            client
                .stop(machine.machine_id.clone())
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", safe(&machine.machine_id));
            Ok(0)
        }
        args::Command::Start(reference) => {
            let mut client = connect(&socket).await?;
            let machine = resolve(&mut client, &reference).await?;
            let request_id = random_uuid().map_err(|_| error("cannot generate request ID"))?;
            client
                .restart(wire::RestartMachineRequest {
                    machine_id: machine.machine_id.clone(),
                    request_id,
                    ..Default::default()
                })
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", safe(&machine.machine_id));
            Ok(0)
        }
        args::Command::VolumeCreate { name, path } => {
            let mut client = connect(&socket).await?;
            let volume = client
                .create_volume(wire::CreateVolumeRequest { name, path })
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", volume_row(&volume));
            Ok(0)
        }
        args::Command::VolumeOpen(name) => {
            let mut client = connect(&socket).await?;
            let volume = client
                .get_volume(name)
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", volume_row(&volume));
            Ok(0)
        }
        args::Command::VolumeRm(name) => {
            let mut client = connect(&socket).await?;
            let volume = client
                .delete_volume(name)
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", safe(&volume.name));
            Ok(0)
        }
        args::Command::Snapshot {
            machine,
            name,
            volume_mode,
        } => {
            let mut client = connect(&socket).await?;
            let machine = resolve(&mut client, &machine).await?;
            let request_id = random_uuid().map_err(|_| error("cannot generate request ID"))?;
            let snapshot = client
                .snapshot(wire::CreateSnapshotRequest {
                    request_id,
                    source: machine.machine_id,
                    name,
                    volume_mode: wire_mode(volume_mode),
                    ..Default::default()
                })
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", safe(&snapshot.name));
            Ok(0)
        }
        args::Command::Fork {
            machine,
            name,
            volume_mode,
        } => {
            let mut client = connect(&socket).await?;
            let machine = resolve(&mut client, &machine).await?;
            let request_id = random_uuid().map_err(|_| error("cannot generate request ID"))?;
            let child = client
                .fork(wire::ForkMachineRequest {
                    request_id,
                    source: machine.machine_id,
                    name: name.unwrap_or_default(),
                    volume_mode: wire_mode(volume_mode),
                    ..Default::default()
                })
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", safe(&child.machine_id));
            Ok(0)
        }
        args::Command::Rm { machine, force } => {
            let mut client = connect(&socket).await?;
            let machine = resolve(&mut client, &machine).await?;
            if !force && machine.state == wire::MachineState::Running as i32 {
                return Err(error(format!(
                    "machine {} is running: stop it first or use rm -f",
                    safe(&machine.machine_id)
                ))
                .into());
            }
            foreground::cleanup(&mut client, machine.machine_id.clone()).await?;
            println!("{}", safe(&machine.machine_id));
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_socket_is_used_only_when_root_owns_it() {
        use std::os::unix::{fs::PermissionsExt, net::UnixListener};

        let me = rustix::process::geteuid().as_raw();
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("host.sock");
        assert_eq!(system_socket(&socket, me).unwrap(), None);
        let listener = UnixListener::bind(&socket).unwrap();
        // 0666 is how the system unit creates it.
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o666)).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(system_socket(&socket, me).unwrap(), Some(socket.clone()));
        // Planted: owned by someone else than the trusted root.
        let planted = system_socket(&socket, me + 1).unwrap_err().to_string();
        assert!(planted.contains("owned by root"), "{planted}");
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o775)).unwrap();
        let writable = system_socket(&socket, me).unwrap_err().to_string();
        assert!(writable.contains("not writable"), "{writable}");
        drop(listener);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        // Stale socket: nothing answers, the user host is next.
        assert_eq!(system_socket(&socket, me).unwrap(), None);
    }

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
            "id\\n\t\tsha256:\\u{1b}x\trunning"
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
        assert_eq!(row("alpine:3.20"), "m\t\talpine:3.20\trunning");
        assert_eq!(row(""), "m\t\tsha256:abababababab\trunning");
    }

    fn machine(id: &str, name: &str, state: wire::MachineState) -> wire::Machine {
        wire::Machine {
            machine_id: id.into(),
            name: name.into(),
            state: state as i32,
            ..Default::default()
        }
    }

    #[test]
    fn a_reference_is_an_id_first_then_a_live_unique_name() {
        use wire::MachineState::{Destroyed, Running, Stopped};
        let machines = [
            machine("a1", "web", Running),
            machine("b2", "a1", Running),
            machine("c3", "old", Destroyed),
            machine("d4", "old", Stopped),
            machine("e5", "twin", Running),
            machine("f6", "twin", Stopped),
            machine("g7", "gone", Destroyed),
        ];
        let id = |reference| pick(&machines, reference).map(|m| m.machine_id.as_str());
        assert_eq!(id("a1").unwrap(), "a1", "an ID beats a name");
        assert_eq!(id("web").unwrap(), "a1");
        assert_eq!(id("old").unwrap(), "d4", "destroyed machines have no name");
        let ambiguous = id("twin").unwrap_err().to_string();
        assert!(ambiguous.contains("twin") && ambiguous.contains("e5") && ambiguous.contains("f6"));
        for unknown in ["gone", "nope", ""] {
            assert!(
                id(unknown)
                    .unwrap_err()
                    .to_string()
                    .contains("no such machine")
            );
        }
    }

    #[test]
    fn inventory_shows_the_name_and_leaves_an_empty_one_blank() {
        let row = |name: &str| {
            inventory_row(&wire::Machine {
                name: name.into(),
                ..machine("m", name, wire::MachineState::Running)
            })
            .unwrap()
        };
        assert_eq!(row("web"), "m\tweb\t\trunning");
        assert_eq!(row(""), "m\t\t\trunning");
    }

    #[test]
    fn inventory_names_states_and_omits_destroyed_machines() {
        let row = |state: wire::MachineState| {
            inventory_row(&wire::Machine {
                state: state as i32,
                ..Default::default()
            })
        };
        assert_eq!(row(wire::MachineState::Stopped).unwrap(), "\t\t\tstopped");
        assert_eq!(
            row(wire::MachineState::CleanupFailed).unwrap(),
            "\t\t\tcleanup_failed"
        );
        assert_eq!(
            row(wire::MachineState::Unspecified).unwrap(),
            "\t\t\tunknown"
        );
        assert_eq!(row(wire::MachineState::Destroyed), None);
    }
}
