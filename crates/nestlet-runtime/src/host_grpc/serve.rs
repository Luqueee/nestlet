//! The endpoint of a host: its socket or named pipe, who may use it, and serving it until a signal
//! ends the host.

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::{fs, io, path::Path, sync::Arc, time::Duration};

use nestlet_vmm::sys;
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
#[cfg(unix)]
use tokio_stream::{Stream, StreamExt, wrappers::UnixListenerStream};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, INFINITE, WaitForSingleObject},
};

#[cfg(unix)]
use super::create_private_dir;
use super::{Config, invalid, machines};
use crate::install;
#[cfg(windows)]
use crate::{
    hypervisor,
    pipe::Listener,
    session_end::{self, SessionEnd},
};

#[cfg(unix)]
type Listener = UnixListener;

#[cfg(windows)]
fn bind(pipe: &Path) -> io::Result<Listener> {
    Listener::bind(pipe)
}

#[cfg(unix)]
fn bind(socket: &Path) -> io::Result<UnixListener> {
    if install::is_system() {
        return bind_with(socket, 0o755, 0o666);
    }
    bind_with(socket, 0o700, 0o600)
}

/// Bind `socket` in a directory that already has `dir_mode` and is the host's own, and give the
/// socket `socket_mode`.
#[cfg(unix)]
fn bind_with(socket: &Path, dir_mode: u32, socket_mode: u32) -> io::Result<UnixListener> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute() && socket.file_name().is_some())
        .ok_or_else(|| invalid("socket must have an absolute path"))?;
    let metadata = fs::symlink_metadata(dir)?;
    if !metadata.is_dir()
        || metadata.mode() & 0o7777 != dir_mode
        || metadata.uid() != sys::user_id()
    {
        return Err(invalid(format!(
            "socket directory must be owned by this user with mode {dir_mode:04o}"
        )));
    }
    if !nestlet_vmm::fits_socket_address(socket) {
        return Err(invalid(format!(
            "the socket path {} has {} bytes and a socket of this system takes {}: use a shorter path",
            socket.display(),
            socket.as_os_str().len(),
            sys::SOCKET_PATH_BYTES - 1
        )));
    }
    let listener = claim(socket).map_err(|error| {
        if error.kind() != io::ErrorKind::AddrInUse {
            return error;
        }
        io::Error::new(
            error.kind(),
            format!("{} is already in use: {HOLDERS}", socket.display()),
        )
    })?;
    fs::set_permissions(socket, fs::Permissions::from_mode(socket_mode))?;
    Ok(listener)
}

#[cfg(all(unix, not(target_os = "macos")))]
const HOLDERS: &str = "another host serves it, systemd holds it (`systemctl --user stop nestletd.socket nestletd.service` to run a foreground host), or a stale socket file is left (remove it)";
#[cfg(target_os = "macos")]
const HOLDERS: &str =
    "another host serves it (`nestlet daemon stop` ends the one that starts at login)";

/// No probing connect: it would make systemd start the service for a held socket.
#[cfg(all(unix, not(target_os = "macos")))]
fn claim(socket: &Path) -> io::Result<UnixListener> {
    UnixListener::bind(socket)
}

/// launchd holds no socket, so one where nobody listens is what a killed host left: it is replaced.
#[cfg(target_os = "macos")]
fn claim(socket: &Path) -> io::Result<UnixListener> {
    let taken = match UnixListener::bind(socket) {
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => error,
        bound => return bound,
    };
    match std::os::unix::net::UnixStream::connect(socket) {
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
            fs::remove_file(socket)?;
            UnixListener::bind(socket)
        }
        _ => Err(taken),
    }
}

/// The descriptor systemd passes first (`SD_LISTEN_FDS_START`).
#[cfg(target_os = "linux")]
const LISTEN_FD: std::os::fd::RawFd = 3;

#[cfg(target_os = "linux")]
fn socket_option(fd: std::os::fd::RawFd, name: libc::c_int) -> io::Result<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut length = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `value` and `length` describe a writable c_int; an invalid fd only yields an error.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            name,
            (&raw mut value).cast(),
            &raw mut length,
        )
    };
    if result == 0 {
        Ok(value)
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The listening socket systemd passed, per `sd_listen_fds`: `listen_pid` must be this process
/// (`pid`) and `listen_fds` exactly one descriptor, `fd`, which must be a listening Unix stream
/// socket. `Ok(None)` means no socket is meant for this process (the reason of a PID mismatch
/// goes to the log); a descriptor that is meant for it but unusable is an error. The adopted
/// descriptor is close-on-exec so machines' processes never inherit it.
#[cfg(target_os = "linux")]
fn adopt_listener(
    listen_pid: Option<std::ffi::OsString>,
    listen_fds: Option<std::ffi::OsString>,
    pid: u32,
    fd: std::os::fd::RawFd,
) -> io::Result<Option<std::os::unix::net::UnixListener>> {
    use std::os::fd::FromRawFd;
    let (Some(listen_pid), Some(listen_fds)) = (listen_pid, listen_fds) else {
        return Ok(None);
    };
    let parse =
        |value: &std::ffi::OsString| value.to_str().and_then(|text| text.parse::<u64>().ok());
    if parse(&listen_pid) != Some(pid.into()) {
        eprintln!(
            "nestletd: ignoring LISTEN_FDS: LISTEN_PID {listen_pid:?} is not this process ({pid})"
        );
        return Ok(None);
    }
    match parse(&listen_fds) {
        Some(0) => return Ok(None),
        Some(1) => {}
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("LISTEN_FDS is {listen_fds:?}: the host serves exactly one socket"),
            ));
        }
    }
    let unusable = |why: String| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("inherited descriptor {fd} is not a listening Unix stream socket: {why}"),
        )
    };
    let domain = socket_option(fd, libc::SO_DOMAIN).map_err(|e| unusable(e.to_string()))?;
    let kind = socket_option(fd, libc::SO_TYPE).map_err(|e| unusable(e.to_string()))?;
    let listening = socket_option(fd, libc::SO_ACCEPTCONN).map_err(|e| unusable(e.to_string()))?;
    if domain != libc::AF_UNIX || kind != libc::SOCK_STREAM || listening == 0 {
        return Err(unusable("wrong domain, type or not listening".into()));
    }
    // SAFETY: the activation protocol hands this descriptor to this process, and it was just
    // checked to be a socket; nothing else owns it.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
    // SAFETY: plain flag change on the descriptor we now own.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    listener.set_nonblocking(true)?;
    Ok(Some(listener))
}

/// Take the socket systemd passed (if any) and clear the activation variables so no child
/// process mistakes them for its own.
#[cfg(target_os = "linux")]
fn inherited_listener() -> io::Result<Option<UnixListener>> {
    use std::env;
    let take = |name: &str| {
        let value = env::var_os(name);
        // SAFETY: called at host start, before the runtime has spawned any thread.
        unsafe { env::remove_var(name) };
        value
    };
    let (pid, fds) = (take("LISTEN_PID"), take("LISTEN_FDS"));
    take("LISTEN_FDNAMES");
    adopt_listener(pid, fds, std::process::id(), LISTEN_FD)?
        .map(UnixListener::from_std)
        .transpose()
}

/// Who may use the socket: a user host serves only its own user, a system host every user whose
/// credentials it can read (the caller of each request is that user).
#[cfg(unix)]
#[derive(Clone, Copy)]
enum Admission {
    User(u32),
    Anyone,
}

#[cfg(unix)]
impl Admission {
    fn of_this_host() -> Self {
        if install::is_system() {
            Self::Anyone
        } else {
            Self::User(sys::user_id())
        }
    }
}

/// Whether a peer may use the socket. A peer whose credentials cannot be read (`None`) is
/// refused, and in a user host root is not special.
#[cfg(unix)]
fn peer_allowed(peer_uid: Option<u32>, admission: Admission) -> bool {
    match (peer_uid, admission) {
        (None, _) => false,
        (Some(uid), Admission::User(host)) => uid == host,
        (Some(_), Admission::Anyone) => true,
    }
}

/// Keeps the connections `admission` allows and closes every other one before a request is read:
/// the check behind the directory and socket modes, for a mode relaxed after start or a
/// descriptor handed to another user's process. In a user host, processes of its user are not
/// told apart.
#[cfg(unix)]
fn admit(
    incoming: impl Stream<Item = io::Result<UnixStream>>,
    admission: Admission,
) -> impl Stream<Item = io::Result<UnixStream>> {
    incoming.filter(move |accepted| {
        let Ok(stream) = accepted else { return true };
        let uid = match stream.peer_cred() {
            Ok(credentials) => Some(credentials.uid()),
            // macOS forgets a peer that already hung up, as one that only asks if the host answers.
            Err(error) if error.kind() == io::ErrorKind::NotConnected => return false,
            Err(_) => None,
        };
        let allowed = peer_allowed(uid, admission);
        if !allowed {
            match uid {
                Some(uid) => eprintln!("nestletd: refused a connection from uid {uid}"),
                None => eprintln!("nestletd: refused a connection with unreadable credentials"),
            }
        }
        allowed
    })
}

/// The most a shutdown takes to destroy the machines: the time a machine's own teardown may take
/// (`machines::qemu::SHUTDOWN_TIMEOUT`) and some margin for the others and for the cleanup around it.
/// `nestlet daemon install` gives the service a stop timeout above this.
pub(crate) const SHUTDOWN_BOUND: Duration = Duration::from_secs(40);

/// What a killed shutdown waits for the processes it killed to be reaped.
const FORCE_WAIT: Duration = Duration::from_secs(5);

/// The signals that end the host.
#[cfg(unix)]
struct Terminations([tokio::signal::unix::Signal; 3], [&'static str; 3]);

#[cfg(unix)]
impl Terminations {
    fn new() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self(
            [
                signal(SignalKind::terminate())?,
                signal(SignalKind::interrupt())?,
                signal(SignalKind::hangup())?,
            ],
            ["SIGTERM", "SIGINT", "SIGHUP"],
        ))
    }

    async fn next(&mut self) -> &'static str {
        let [term, int, hup] = &mut self.0;
        tokio::select! {
            _ = term.recv() => self.1[0],
            _ = int.recv() => self.1[1],
            _ = hup.recv() => self.1[2],
        }
    }
}

/// What ends the host: the events of its console, the end of the Windows session, and the event
/// `nestlet daemon stop` sets.
#[cfg(windows)]
struct Terminations {
    ctrl_c: tokio::signal::windows::CtrlC,
    ctrl_break: tokio::signal::windows::CtrlBreak,
    close: tokio::signal::windows::CtrlClose,
    logoff: tokio::signal::windows::CtrlLogoff,
    shutdown: tokio::signal::windows::CtrlShutdown,
    stop: tokio::sync::mpsc::Receiver<()>,
    session: SessionEnd,
    ending: bool,
}

#[cfg(windows)]
impl Terminations {
    fn new() -> io::Result<Self> {
        use tokio::signal::windows;
        Ok(Self {
            ctrl_c: windows::ctrl_c()?,
            ctrl_break: windows::ctrl_break()?,
            close: windows::ctrl_close()?,
            logoff: windows::ctrl_logoff()?,
            shutdown: windows::ctrl_shutdown()?,
            stop: stop_event()?,
            session: session_end::watch(SHUTDOWN_BOUND + FORCE_WAIT)?,
            ending: false,
        })
    }

    async fn next(&mut self) -> &'static str {
        loop {
            let (signal, from_windows) = tokio::select! {
                _ = self.ctrl_c.recv() => ("Ctrl-C", false),
                _ = self.ctrl_break.recv() => ("Ctrl-Break", false),
                Some(()) = self.stop.recv() => ("stop requested", false),
                _ = self.close.recv() => ("console closed", true),
                _ = self.logoff.recv() => ("sign-out", true),
                _ = self.shutdown.recv() => ("system shutdown", true),
                Some(()) = self.session.ending.recv() => ("Windows session ending", true),
            };
            // Windows may tell of one end twice, and a second signal kills what is left.
            if !(from_windows && self.ending) {
                self.ending = true;
                return signal;
            }
        }
    }
}

/// Create the stop event of this host, which only its user can open, and wait for it on a thread of
/// its own: the runtime has one thread, which must stay free.
#[cfg(windows)]
fn stop_event() -> io::Result<tokio::sync::mpsc::Receiver<()>> {
    let name = install::stop_event(std::process::id());
    let access = sys::Access::user_only()?;
    // SAFETY: the name ends in NUL, and the attributes and `access` outlive the call. The second
    // call only reads what the first one left.
    let (event, exists) = unsafe {
        let event = CreateEventW(&access.attributes(), 0, 0, name.as_ptr());
        (event, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if event.is_null() || exists {
        let error = io::Error::last_os_error();
        return Err(io::Error::new(
            error.kind(),
            format!(
                "cannot create the event that stops this host ({error}): another process holds {}; end it and start the host again",
                String::from_utf16_lossy(&name[..name.len() - 1])
            ),
        ));
    }
    // SAFETY: the call returned a handle that nothing else owns.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let (sender, receiver) = tokio::sync::mpsc::channel(1);
    std::thread::Builder::new()
        .name("nestlet-stop".into())
        .spawn(move || {
            // SAFETY: this thread owns the handle it waits on.
            while unsafe { WaitForSingleObject(event.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0
                && sender.blocking_send(()).is_ok()
            {}
        })?;
    Ok(receiver)
}

/// The state directory holds what machines run from: nobody else may change it.
#[cfg(windows)]
fn private_state_dir() -> io::Result<()> {
    let dir = install::state_dir()?;
    let failed = |what: &str, error: io::Error| {
        io::Error::new(
            error.kind(),
            format!("cannot {what} {}: {error}", dir.display()),
        )
    };
    sys::create_private_dir_all(&dir).map_err(|error| failed("create", error))?;
    // Windows lets a user into a directory whose parent is closed to them, so those inside count.
    let mut dirs = vec![dir.clone()];
    for entry in std::fs::read_dir(&dir).map_err(|error| failed("list", error))? {
        let entry = entry.map_err(|error| failed("list", error))?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    let mut opened = None;
    for inside in dirs {
        if sys::open_to_others(&inside, sys::CHANGE)
            .map_err(|error| failed("check who can change", error))?
        {
            opened = Some(inside);
            break;
        }
    }
    let Some(opened) = opened else {
        return Ok(());
    };
    let (opened, dir, user) = (opened.display(), dir.display(), sys::user_sid()?);
    Err(invalid(format!(
        "{opened} can be changed by other users. Give it back to yourself, then start the host again: run `icacls \"{dir}\" /reset /t` and then `icacls \"{dir}\" /inheritance:r /grant \"*{user}:(OI)(CI)F\" \"*S-1-5-18:(OI)(CI)F\" \"*S-1-5-32-544:(OI)(CI)F\"`"
    )))
}

/// The host's gRPC server, before its services. An SDK keeps one connection for all its calls, so
/// the connection has the largest window HTTP/2 allows: input a process does not read fills its own
/// stream's window of 1 MiB and nothing else.
pub(super) fn server() -> tonic::transport::Server {
    tonic::transport::Server::builder().initial_connection_window_size(u32::MAX >> 1)
}

/// Serve the host: the configuration at `config_file`, else `NESTLET_CONFIG`, else the user's
/// `host.json`, else the defaults.
///
/// SIGTERM, SIGINT and SIGHUP end it, and on Windows the events of its console and its stop event:
/// no new connection or machine start is accepted, every machine is destroyed (a start in progress
/// is cut short), and the call returns `Ok` once no process of a machine is left. A second signal,
/// or [`SHUTDOWN_BOUND`] passing, kills what is left instead and returns an error.
pub async fn serve_host(config_file: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let signals = Terminations::new();
    #[cfg(target_os = "linux")]
    let inherited = inherited_listener()?;
    // Only systemd passes a socket.
    #[cfg(not(target_os = "linux"))]
    let inherited: Option<Listener> = None;
    // Only a host that systemd, launchd or `nestlet daemon` started records its cause: one started
    // by hand prints it to its terminal.
    #[cfg(windows)]
    let record = install::is_signin()
        .then(install::default_socket)
        .and_then(Result::ok)
        .map(|pipe| install::start_error_file(&pipe));
    #[cfg(all(unix, not(target_os = "macos")))]
    let record = inherited
        .as_ref()
        .and_then(|listener| listener.local_addr().ok())
        .and_then(|address| address.as_pathname().map(install::start_error_file));
    #[cfg(target_os = "macos")]
    let record = std::env::var_os("XPC_SERVICE_NAME")
        .filter(|name| name == install::LAUNCH_AGENT)
        .and_then(|_| install::default_socket().ok())
        .map(|socket| install::start_error_file(&socket));
    let result = match signals {
        Ok(signals) => serve(signals, inherited, config_file, record.as_deref()).await,
        Err(error) => Err(error.into()),
    };
    if let (Err(error), Some(path)) = (&result, &record)
        && let Err(write) = install::write_start_error(path, &error.to_string())
    {
        eprintln!(
            "nestletd: cannot record the error in {}: {write}",
            path.display()
        );
    }
    result
}

async fn serve(
    mut signals: Terminations,
    inherited: Option<Listener>,
    config_file: Option<&Path>,
    record: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    nestlet_vmm::check_spawner()?;
    install::check_engine()?;
    #[cfg(windows)]
    {
        hypervisor::check()?;
        private_state_dir()?;
    }
    let config = Config::open(config_file)?;
    config.validate_host()?;
    // Under socket activation systemd owns the socket and its modes; `socket` is ignored. launchd
    // passes none, and its host ignores `socket` too, as the one Windows starts at sign-in does:
    // `nestlet daemon` knows only the default one.
    let socket = match inherited {
        Some(_) => None,
        None => {
            let named = record.is_none() && config.socket.is_some();
            let socket = if named {
                config.socket()?
            } else {
                install::default_socket()?
            };
            // A pipe is in no directory.
            #[cfg(unix)]
            if !named {
                let dir = socket.parent().expect("a default socket has a directory");
                if install::is_system() {
                    // Clients check that root owns it; everyone must be able to reach the socket.
                    fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o755)
                        .create(dir)?;
                } else {
                    create_private_dir(dir)?;
                }
            }
            Some(socket)
        }
    };
    let host = Arc::new(config.host()?);
    let ttl = Duration::from_millis(config.lease_ms.into());
    let statistics = config.foreground_guest_statistics;
    let machines = config
        .into_service(host.clone(), ttl)?
        .with_foreground_guest_statistics(statistics);
    /// Image archive chunks are 1 MiB; the rest of the machines service sends far less.
    const MACHINES_MESSAGE_BYTES: usize = 2 * 1024 * 1024;
    let listener = match (inherited, socket) {
        (Some(listener), _) => listener,
        (None, socket) => bind(&socket.expect("a host without an inherited socket has a path"))?,
    };
    // This start succeeded: a cause left by an earlier one no longer applies.
    if let Some(path) = record
        && let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("nestletd: cannot remove {}: {error}", path.display());
    }
    #[cfg(unix)]
    let incoming = admit(UnixListenerStream::new(listener), Admission::of_this_host());
    // Only this user can open the pipe: its access list is the admission.
    #[cfg(windows)]
    let incoming = listener.incoming();
    // A connection that goes silent is dropped, which ends its owner streams.
    let (closing, closed) = tokio::sync::watch::channel(false);
    let (interval, timeout) = machines::keepalive(ttl);
    let server = server()
        .http2_keepalive_interval(Some(interval))
        .http2_keepalive_timeout(Some(timeout))
        .add_service(
            machines::wire::machines_service_server::MachinesServiceServer::new(machines.clone())
                .max_decoding_message_size(MACHINES_MESSAGE_BYTES),
        )
        .serve_with_incoming_shutdown(incoming, async move {
            let _ = closed.clone().wait_for(|closing| *closing).await;
        });
    let mut server = Box::pin(server);
    let mut timer = tokio::time::interval(machines::sweep(ttl));
    let signal = loop {
        tokio::select! {
            result = &mut server => return result.map_err(Into::into),
            signal = signals.next() => break signal,
            _ = timer.tick() => {
                let machines = machines.clone();
                let sweep = tokio::task::spawn_blocking(move || machines.expire());
                tokio::select! {
                    result = &mut server => return result.map_err(Into::into),
                    signal = signals.next() => break signal,
                    result = sweep => { result?; }
                }
            }
        }
    };
    eprintln!("nestletd: {signal}: refusing new work and ending the machines");
    // Stops accepting connections; the server keeps answering the ones it has until we leave,
    // so owners see their machines end.
    closing.send_replace(true);
    let abort = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let work = {
        let (machines, abort) = (machines.clone(), abort.clone());
        tokio::task::spawn_blocking(move || machines.shutdown(&abort))
    };
    tokio::pin!(work);
    let deadline = tokio::time::sleep(SHUTDOWN_BOUND);
    tokio::pin!(deadline);
    let (mut forced, mut served) = (None, false);
    let outcome = loop {
        tokio::select! {
            result = &mut work => break result.map_err(|error| error.to_string()).and_then(|r| r),
            _ = &mut server, if !served => served = true,
            signal = signals.next(), if forced.is_none() => {
                forced = Some(format!("{signal} received again"));
                eprintln!("nestletd: {signal} again: killing what is left");
                abort.store(true, std::sync::atomic::Ordering::SeqCst);
                deadline.as_mut().reset(tokio::time::Instant::now() + FORCE_WAIT);
            }
            _ = &mut deadline => {
                if forced.is_some() {
                    break Err("killed processes were not confirmed gone".into());
                }
                forced = Some(format!("shutdown took more than {}s", SHUTDOWN_BOUND.as_secs()));
                eprintln!("nestletd: {}: killing what is left", forced.as_ref().unwrap());
                abort.store(true, std::sync::atomic::Ordering::SeqCst);
                deadline.as_mut().reset(tokio::time::Instant::now() + FORCE_WAIT);
            }
        }
    };
    drop(server);
    drop(machines);
    match (outcome, forced) {
        (Ok(()), None) => {
            eprintln!("nestletd: every machine is destroyed or kept");
            Ok(())
        }
        (outcome, forced) => {
            let why = forced.or(outcome.err()).unwrap_or_default();
            eprintln!("nestletd: shutdown incomplete: {why}");
            Err(format!("shutdown incomplete: {why}").into())
        }
    }
}

#[cfg(all(test, unix))]
#[path = "../../tests/unit/host_grpc_serve.rs"]
mod tests;
