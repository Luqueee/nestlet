use std::{
    env,
    error::Error,
    io,
    path::{Path, PathBuf},
    time::Duration,
};
#[cfg(unix)]
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
};

use hyper_util::rt::TokioIo;
use nestlet_vmm::sys;
use tonic::transport::Endpoint;

#[cfg(windows)]
use crate::pipe;
use crate::{host_grpc::machines::wire, install};

mod args;
// Hosts of other systems only check their guest files: they come in the archive.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) mod assets;
#[cfg(target_os = "linux")]
mod bootstrap;
#[cfg(test)]
mod boundary;
mod client;
mod completion;
#[cfg(target_os = "linux")]
mod daemon;
mod foreground;
mod help;
#[cfg(target_os = "macos")]
mod launchd;
#[cfg(target_os = "linux")]
mod provenance;
#[cfg(target_os = "linux")]
mod setup;
#[cfg(windows)]
mod signin;
#[cfg(windows)]
pub use signin::start_at_signin;
mod terminal;
#[cfg(target_os = "linux")]
mod update;

const TIMEOUT: Duration = Duration::from_secs(5);
/// A socket-activated host starts on the first connection, so the handshake may wait for it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
fn color_enabled(terminal: bool, no_color: bool) -> bool {
    terminal && !no_color
}

fn style_when(value: &str, code: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[{code}m{value}\x1b[0m")
    } else {
        value.to_owned()
    }
}

fn style(value: &str, code: &str) -> String {
    use std::io::IsTerminal;
    style_when(
        value,
        code,
        color_enabled(
            io::stdout().is_terminal(),
            env::var_os("NO_COLOR").is_some(),
        ),
    )
}

fn style_stderr(value: &str, code: &str) -> String {
    use std::io::IsTerminal;
    style_when(
        value,
        code,
        color_enabled(
            io::stderr().is_terminal(),
            env::var_os("NO_COLOR").is_some(),
        ),
    )
}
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
        #[cfg(unix)]
        None => match system_socket(Path::new(install::SYSTEM_SOCKET), 0)? {
            Some(path) => Ok(path),
            None => install::default_socket(),
        },
        #[cfg(windows)]
        None => install::default_socket(),
    }
}

/// Whether `socket` and its directory may be trusted as a host of `root`: the system socket is
/// mode 0666 by design, so only its owner counts; its directory must not be writable by others.
#[cfg(unix)]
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
#[cfg(unix)]
fn system_socket(socket: &Path, root: u32) -> io::Result<Option<PathBuf>> {
    let (Some(dir), Ok(file)) = (socket.parent(), fs::symlink_metadata(socket)) else {
        return Ok(None);
    };
    let dir = fs::symlink_metadata(dir)?;
    check_system_socket(&dir, &file, root).map_err(|why| {
        error(format!(
            "refusing the system host socket {}: {why} (use `--host` to name another host, or `nestlet daemon install --user`)",
            socket.display()
        ))
    })?;
    Ok(std::os::unix::net::UnixStream::connect(socket)
        .is_ok()
        .then(|| socket.to_owned()))
}

const GET_A_HOST: &str = if cfg!(target_os = "linux") {
    "run `nestlet daemon install`, use `nestlet daemon install --user`, or start `nestletd` in a terminal"
} else {
    "run `nestlet daemon install`, or start `nestletd` in a terminal"
};

/// Nothing answers at `socket`: say how to get a host.
fn no_host(socket: &Path) -> io::Error {
    error(format!(
        "no host answers at {}: {GET_A_HOST}",
        socket.display()
    ))
}

fn warn_machines() {
    eprintln!(
        "{} stopping the daemon can interrupt or destroy running machines.",
        style_stderr("Warning:", "38;2;187;122;63")
    );
}

fn valid_argv(argv: &[String]) -> bool {
    argv.first().is_some_and(|s| !s.is_empty()) && argv.iter().all(|s| !s.contains('\0'))
}

/// Refuse a socket that somebody else could have put there.
#[cfg(unix)]
fn check_socket(socket: &Path) -> io::Result<()> {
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
        )));
    }
    Ok(())
}

async fn connect(socket: &Path) -> Result<client::Client, Box<dyn Error>> {
    #[cfg(unix)]
    check_socket(socket)?;
    // The channel hides why a connection failed.
    #[cfg(windows)]
    drop(
        tokio::time::timeout(CONNECT_TIMEOUT, pipe::connect(socket))
            .await
            .map_err(|_| error("host connection timed out"))?
            .map_err(|failure| match failure.kind() {
                io::ErrorKind::NotFound => no_host(socket),
                _ => failure,
            })?,
    );
    let path = socket.to_owned();
    let channel = tokio::time::timeout(
        CONNECT_TIMEOUT,
        Endpoint::from_static("http://[::]:50051").connect_with_connector(tower::service_fn(
            move |_| {
                let path = path.clone();
                async move {
                    #[cfg(unix)]
                    let stream = tokio::net::UnixStream::connect(path).await;
                    #[cfg(windows)]
                    let stream = pipe::connect(&path).await;
                    stream.map(TokioIo::new)
                }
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
    sys::random(&mut bytes)?;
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

/// An older host ignores what it does not know: it would save the memory of the machine, or start
/// one from nothing.
async fn requires_disk_snapshots(client: &mut client::Client) -> io::Result<()> {
    let capabilities = client
        .negotiate()
        .await
        .map_err(|status| refusal(&status))?;
    if capabilities.disk_snapshots {
        Ok(())
    } else if cfg!(target_os = "macos") {
        Err(error("snapshots are not available on macOS"))
    } else {
        Err(error("this host does not support disk snapshots"))
    }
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

const INVENTORY_HEADER: [&str; 5] = ["NAME", "STATUS", "IMAGE", "UPTIME", "RESOURCES"];

const SNAPSHOTS_HEADER: [&str; 5] = ["NAME", "KIND", "IMAGE", "CREATED", "SIZE"];

/// Aligned on a terminal; tab-separated otherwise.
fn print_rows(header: [&str; 5], rows: &[[String; 5]]) {
    use std::io::IsTerminal;
    if io::stdout().is_terminal() {
        print!("{}", aligned_table(header, rows));
    } else {
        println!("{}", header.join("\t"));
        for row in rows {
            println!("{}", row.join("\t"));
        }
    }
}

/// Rows aligned to their widest cell, with colored states.
fn aligned_table(header: [&str; 5], rows: &[[String; 5]]) -> String {
    let widths: [usize; 4] = std::array::from_fn(|column| {
        rows.iter()
            .map(|row| row[column].chars().count())
            .fold(header[column].len(), usize::max)
    });
    let mut table = String::new();
    for row in std::iter::once(header.map(str::to_owned)).chain(rows.iter().cloned()) {
        for (column, width) in widths.iter().enumerate() {
            let cell = &row[column];
            // Pad outside the color codes, which take no space on screen.
            let padding = " ".repeat(width - cell.chars().count() + 3);
            let cell = match (column, cell.as_str()) {
                (1, "running") => style(cell, "32"),
                (1, "stopped") => style(cell, "38;2;187;122;63"),
                (1, "cleanup_failed") => style(cell, "31"),
                _ => cell.clone(),
            };
            table.push_str(&cell);
            table.push_str(&padding);
        }
        table.push_str(&row[4]);
        table.push('\n');
    }
    table
}

/// The inventory cells of a machine; a destroyed one is gone, as a released workspace was.
fn inventory_row(
    machine: &wire::Machine,
    metrics: Option<&wire::GetMachineMetricsResponse>,
) -> Option<[String; 5]> {
    let state = match wire::MachineState::try_from(machine.state) {
        Ok(wire::MachineState::Running) => "running",
        Ok(wire::MachineState::Stopped) => "stopped",
        Ok(wire::MachineState::Destroyed) => return None,
        Ok(wire::MachineState::CleanupFailed) => "cleanup_failed",
        _ => "unknown",
    };
    let name = safe(if machine.name.is_empty() {
        &machine.machine_id
    } else {
        &machine.name
    });
    let image = if machine.image_reference.is_empty() {
        let digest = &machine.image_digest;
        digest.get(..19).unwrap_or(digest)
    } else {
        &machine.image_reference
    };
    let image = if image.is_empty() {
        "—".to_owned()
    } else {
        safe(image)
    };
    let uptime = metrics
        .and_then(|m| m.uptime_ms)
        .filter(|_| state == "running")
        .map(|milliseconds| format_uptime(milliseconds / 1_000))
        .unwrap_or_else(|| "—".into());
    let cpu = metrics
        .and_then(|m| m.cpu_percent)
        .map(|p| format!("{p:.1}%"))
        .unwrap_or_else(|| "—".into());
    let memory = match metrics
        .and_then(|m| m.memory_used_bytes)
        .zip(metrics.and_then(|m| m.memory_total_bytes))
    {
        Some((used, total)) => format!("{} / {} MiB", used / 1_048_576, total / 1_048_576),
        None => "—".into(),
    };
    let resources = format!("CPU {cpu}, RAM {memory}");
    Some([name, state.to_owned(), image, uptime, resources])
}

fn snapshot_row(snapshot: &wire::Snapshot) -> [String; 5] {
    let kind = if snapshot.contains_memory {
        "memory"
    } else {
        "disk"
    };
    let absent = || "—".to_owned();
    [
        safe(&snapshot.name),
        kind.to_owned(),
        if snapshot.image_reference.is_empty() {
            absent()
        } else {
            safe(&snapshot.image_reference)
        },
        snapshot.create_time.map_or_else(absent, |mut time| {
            time.nanos = 0;
            time.to_string()
        }),
        match snapshot.size_bytes {
            0 => absent(),
            bytes => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
        },
    ]
}

fn format_uptime(seconds: u64) -> String {
    if seconds >= 86_400 {
        format!("{}d {}h", seconds / 86_400, seconds % 86_400 / 3_600)
    } else if seconds >= 3_600 {
        format!("{}h {}m", seconds / 3_600, seconds % 3_600 / 60)
    } else if seconds >= 60 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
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
        args::Command::Version => {
            println!("nestlet {}", install::build_version());
            return Ok(0);
        }
        args::Command::Help => {
            help::main();
            return Ok(0);
        }
        args::Command::HelpFor(topic) => {
            help::command(&topic)?;
            return Ok(0);
        }
        args::Command::Completion(shell) => {
            completion::print(&shell)?;
            return Ok(0);
        }
        args::Command::CompletionMachines(state) => {
            // The user is typing: no name is better than an error or a wait.
            if let Ok(socket) = host_socket(host) {
                completion::machines(&socket, state).await;
            }
            return Ok(0);
        }
        #[cfg(target_os = "linux")]
        args::Command::Daemon {
            action,
            user,
            verbose,
            follow,
        } => return Ok(daemon::run(&action, user, verbose, follow)?),
        // A Mac has no system host: `--user` changes nothing.
        #[cfg(target_os = "macos")]
        args::Command::Daemon {
            action,
            user: _,
            verbose,
            follow,
        } => return Ok(launchd::run(&action, verbose, follow)?),
        // Nor has a Windows computer.
        #[cfg(windows)]
        args::Command::Daemon {
            action,
            user: _,
            verbose,
            follow,
        } => return signin::run(&action, verbose, follow).await,
        #[cfg(target_os = "linux")]
        args::Command::Setup(options) => return setup::run(options).await,
        #[cfg(target_os = "macos")]
        args::Command::Setup(options) => return Ok(launchd::setup(&options)?),
        #[cfg(windows)]
        args::Command::Setup(options) => return signin::setup(&options).await,
        #[cfg(target_os = "linux")]
        args::Command::Update { channel, yes } => return update::run(channel, yes).await,
        #[cfg(target_os = "macos")]
        args::Command::Update { .. } => {
            return Err(error("`nestlet update` is not available on macOS: run the installer again (curl -fsSL https://github.com/Luqueee/nestlet/releases/latest/download/install.sh | sh)").into());
        }
        #[cfg(windows)]
        args::Command::Update { .. } => {
            return Err(error("`nestlet update` is not available on Windows: run the installer again (powershell -c \"irm https://github.com/Luqueee/nestlet/releases/latest/download/install.ps1 | iex\")").into());
        }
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
        args::Command::Version
        | args::Command::Help
        | args::Command::HelpFor(_)
        | args::Command::Completion(_)
        | args::Command::CompletionMachines(_)
        | args::Command::Daemon { .. }
        | args::Command::Setup(_)
        | args::Command::Update { .. } => unreachable!(),
        args::Command::List => {
            let mut client = connect(&socket).await?;
            let response = tokio::time::timeout(TIMEOUT, client.list())
                .await
                .map_err(|_| error("host inventory timed out"))?
                .map_err(|_| error("host inventory failed"))?;
            let mut measurements = vec![None; response.machines.len()];
            let mut tasks = tokio::task::JoinSet::new();
            for (index, machine) in response.machines.iter().enumerate() {
                if machine.state != wire::MachineState::Running as i32 {
                    continue;
                }
                let socket = socket.clone();
                let id = machine.machine_id.clone();
                tasks.spawn(async move {
                    let result = tokio::time::timeout(Duration::from_secs(3), async {
                        let mut client = connect(&socket).await.ok()?;
                        client.metrics(id).await.ok()
                    })
                    .await
                    .ok()
                    .flatten();
                    (index, result)
                });
            }
            while let Some(result) = tasks.join_next().await {
                if let Ok((index, metrics)) = result {
                    measurements[index] = metrics;
                }
            }
            let rows: Vec<_> = response
                .machines
                .iter()
                .zip(&measurements)
                .filter_map(|(machine, metrics)| inventory_row(machine, metrics.as_ref()))
                .collect();
            print_rows(INVENTORY_HEADER, &rows);
            Ok(0)
        }
        args::Command::Run {
            image,
            snapshot,
            mut argv,
            mut stdin,
            mut tty,
            network,
            remove,
            name,
            mounts,
        } => {
            let source = match (snapshot, image) {
                (Some(snapshot), _) => foreground::Source::Snapshot(snapshot),
                (None, Some(image)) => foreground::Source::Image(image),
                (None, None) => {
                    stdin = true;
                    tty = true;
                    argv = vec![DEFAULT_SHELL.to_owned()];
                    foreground::Source::Image(DEFAULT_IMAGE.to_owned())
                }
            };
            if let foreground::Source::Image(image) = &source
                && (image.is_empty() || image.len() > 128)
            {
                return Err(error("invalid image reference").into());
            }
            // An empty command is resolved by the run from the image's defaults, once pulled.
            if !argv.is_empty() && !valid_argv(&argv) {
                return Err(error("command must have a valid executable and arguments").into());
            }
            let request_id = random_uuid().map_err(|_| error("cannot generate machine ID"))?;
            let mut client = connect(&socket).await?;
            if matches!(source, foreground::Source::Snapshot(_)) {
                requires_disk_snapshots(&mut client).await?;
            }
            foreground::run(
                client,
                foreground::Start {
                    request_id,
                    name: name.unwrap_or_default(),
                    remove,
                    source,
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
            memory,
            volume_mode,
        } => {
            let mut client = connect(&socket).await?;
            if !memory {
                requires_disk_snapshots(&mut client).await?;
            }
            let machine = resolve(&mut client, &machine).await?;
            let request_id = random_uuid().map_err(|_| error("cannot generate request ID"))?;
            let snapshot = client
                .snapshot(wire::CreateSnapshotRequest {
                    request_id,
                    source: machine.machine_id,
                    name,
                    volume_mode: wire_mode(volume_mode),
                    kind: if memory {
                        wire::SnapshotKind::Memory
                    } else {
                        wire::SnapshotKind::Disk
                    } as i32,
                    ..Default::default()
                })
                .await
                .map_err(|status| refusal(&status))?;
            println!("{}", safe(&snapshot.name));
            Ok(0)
        }
        args::Command::Snapshots => {
            let mut client = connect(&socket).await?;
            requires_disk_snapshots(&mut client).await?;
            let mut snapshots = client
                .list_snapshots()
                .await
                .map_err(|status| refusal(&status))?;
            snapshots.sort_by(|a, b| a.name.cmp(&b.name));
            let rows: Vec<_> = snapshots.iter().map(snapshot_row).collect();
            print_rows(SNAPSHOTS_HEADER, &rows);
            Ok(0)
        }
        args::Command::SnapshotRm(name) => {
            let mut client = connect(&socket).await?;
            let snapshot = client
                .delete_snapshot(name)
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
                    // Nothing holds it once this command ends.
                    ownership_mode: wire::OwnershipMode::Detached as i32,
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
    fn color_is_independent_for_each_stream_and_respects_no_color() {
        for no_color in [false, true] {
            for stdout in [false, true] {
                for stderr in [false, true] {
                    assert_eq!(color_enabled(stdout, no_color), stdout && !no_color);
                    assert_eq!(color_enabled(stderr, no_color), stderr && !no_color);
                    assert_eq!(
                        style_when(
                            "Warning",
                            "38;2;187;122;63",
                            color_enabled(stderr, no_color)
                        ),
                        if stderr && !no_color {
                            "\x1b[38;2;187;122;63mWarning\x1b[0m"
                        } else {
                            "Warning"
                        }
                    );
                }
            }
        }
        assert_eq!(style_when("running", "32", true), "\x1b[32mrunning\x1b[0m");
        assert_eq!(style_when("failed", "31", true), "\x1b[31mfailed\x1b[0m");
    }

    #[cfg(unix)]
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
        // Stale socket: nothing answers, the user host is next. A child that a parallel test is
        // spawning inherits the listener until its exec.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while system_socket(&socket, me).unwrap().is_some() {
            assert!(std::time::Instant::now() < deadline, "the socket answers");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn terminal_environment_is_limited_to_pty_and_valid_term() {
        #[cfg(unix)]
        let not_text = std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]);
        #[cfg(windows)]
        let not_text = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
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
            Some(not_text),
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
            inventory_row(&machine, None).unwrap().join("\t"),
            "id\\n\trunning\tsha256:\\u{1b}x\t—\tCPU —, RAM —"
        );
    }

    #[test]
    fn inventory_shows_the_requested_reference_else_a_short_digest() {
        let row = |reference: &str| {
            inventory_row(
                &wire::Machine {
                    machine_id: "m".into(),
                    image_reference: reference.into(),
                    image_digest: format!("sha256:{}", "ab".repeat(32)),
                    state: wire::MachineState::Running as i32,
                    ..Default::default()
                },
                None,
            )
            .unwrap()
            .join("\t")
        };
        assert_eq!(
            row("alpine:3.20"),
            "m\trunning\talpine:3.20\t—\tCPU —, RAM —"
        );
        assert_eq!(row(""), "m\trunning\tsha256:abababababab\t—\tCPU —, RAM —");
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
            inventory_row(
                &wire::Machine {
                    name: name.into(),
                    ..machine("m", name, wire::MachineState::Running)
                },
                None,
            )
            .unwrap()
            .join("\t")
        };
        assert_eq!(row("web"), "web\trunning\t—\t—\tCPU —, RAM —");
        assert_eq!(row(""), "m\trunning\t—\t—\tCPU —, RAM —");
    }

    #[test]
    fn inventory_columns_line_up_whatever_their_content() {
        let rows = [
            machine(
                "7d12a5ef-aef8-4c1d-ad39-76ac13ffac06",
                "",
                wire::MachineState::Running,
            ),
            machine("m", "web", wire::MachineState::CleanupFailed),
        ]
        .map(|machine| inventory_row(&machine, None).unwrap());
        let table = aligned_table(INVENTORY_HEADER, &rows);
        // Drop the color codes: only what the screen shows has to line up.
        let shown: String = table
            .split('\u{1b}')
            .enumerate()
            .map(|(i, part)| {
                if i == 0 {
                    part
                } else {
                    part.split_once('m').unwrap().1
                }
            })
            .collect();
        let column = |line: &str, text: &str| line[..line.find(text).unwrap()].chars().count();
        let lines: Vec<_> = shown.lines().collect();
        assert_eq!(column(lines[0], "STATUS"), column(lines[1], "running"));
        assert_eq!(
            column(lines[0], "STATUS"),
            column(lines[2], "cleanup_failed")
        );
        assert_eq!(column(lines[0], "RESOURCES"), column(lines[1], "CPU"));
        assert_eq!(column(lines[0], "RESOURCES"), column(lines[2], "CPU"));
    }

    #[test]
    fn snapshots_show_their_kind_image_time_and_size() {
        let disk = wire::Snapshot {
            name: "ready".into(),
            image_reference: "alpine".into(),
            create_time: Some(prost_types::Timestamp {
                seconds: 1_800_000_000,
                nanos: 5,
            }),
            size_bytes: 1_572_864,
            ..Default::default()
        };
        assert_eq!(
            snapshot_row(&disk),
            ["ready", "disk", "alpine", "2027-01-15T08:00:00Z", "1.5 MiB"]
        );
        let memory = wire::Snapshot {
            name: "live".into(),
            contains_memory: true,
            ..Default::default()
        };
        assert_eq!(snapshot_row(&memory), ["live", "memory", "—", "—", "—"]);
    }

    #[test]
    fn inventory_names_states_and_omits_destroyed_machines() {
        let row = |state: wire::MachineState| {
            inventory_row(
                &wire::Machine {
                    state: state as i32,
                    ..Default::default()
                },
                None,
            )
            .map(|cells| cells.join("\t"))
        };
        assert_eq!(
            row(wire::MachineState::Stopped).unwrap(),
            "\tstopped\t—\t—\tCPU —, RAM —"
        );
        assert_eq!(
            row(wire::MachineState::CleanupFailed).unwrap(),
            "\tcleanup_failed\t—\t—\tCPU —, RAM —"
        );
        assert_eq!(
            row(wire::MachineState::Unspecified).unwrap(),
            "\tunknown\t—\t—\tCPU —, RAM —"
        );
        assert_eq!(row(wire::MachineState::Destroyed), None);
    }
}
