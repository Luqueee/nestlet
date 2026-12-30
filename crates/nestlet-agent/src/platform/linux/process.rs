use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(test)]
use crate::process::MAX_PROCESSES;
use crate::process::{ProcessStream, Processes, QUEUE, event};
use nestlet_protocol::v3::{self, process_event::Event};
use tokio::io::{AsyncReadExt, AsyncWriteExt, unix::AsyncFd};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;

mod environment;
mod keeper;

const FRAME: usize = 8192;
const POLL: Duration = Duration::from_millis(20);
const GRACE: Duration = Duration::from_secs(1);
const DRAIN: Duration = Duration::from_secs(1);
/// The most output a command can leave unread when it exits: its two pipes, 64 KiB each.
const LEFTOVER: usize = 128 * 1024;

struct Foreground {
    stdin: bool,
    terminal: Option<nestlet_protocol::v3::TerminalSize>,
    statistics: bool,
    /// User, group and supplementary groups of a guest-root process; `None` keeps the agent's.
    identity: Option<(u32, u32, Vec<u32>)>,
    input: tonic::Streaming<nestlet_protocol::v3::RunInput>,
}

pub(crate) fn valid_size(size: &nestlet_protocol::v3::TerminalSize) -> bool {
    (1..=u16::MAX as u32).contains(&size.rows) && (1..=u16::MAX as u32).contains(&size.cols)
}

fn resize(fd: i32, size: &nestlet_protocol::v3::TerminalSize) -> io::Result<()> {
    let size = libc::winsize {
        ws_row: size.rows as u16,
        ws_col: size.cols as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    if unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn ensure_devpts() -> io::Result<()> {
    const DEVPTS_MAGIC: u64 = 0x1cd1;
    std::fs::create_dir_all("/dev/pts")?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::statfs(c"/dev/pts".as_ptr(), info.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { info.assume_init() }.f_type as u64 == DEVPTS_MAGIC {
        return Ok(());
    }
    if unsafe {
        libc::mount(
            c"devpts".as_ptr(),
            c"/dev/pts".as_ptr(),
            c"devpts".as_ptr(),
            libc::MS_NOSUID | libc::MS_NOEXEC,
            c"mode=0620".as_ptr().cast(),
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn terminal(
    command: &mut Command,
    size: &nestlet_protocol::v3::TerminalSize,
) -> io::Result<OwnedFd> {
    ensure_devpts()?;
    let mut master = -1;
    let mut slave = -1;
    if unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    if unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0
        || unsafe { libc::fcntl(slave.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    resize(master.as_raw_fd(), size)?;
    let input = slave.try_clone()?;
    let output = slave.try_clone()?;
    command
        .stdin(Stdio::from(input))
        .stdout(Stdio::from(output))
        .stderr(Stdio::from(slave));
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(master)
}

async fn write_pipe(fd: &AsyncFd<OwnedFd>, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let mut ready = fd.writable().await?;
        match ready.try_io(|inner| {
            let n = unsafe {
                libc::write(
                    inner.get_ref().as_raw_fd(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                )
            };
            if n < 0 {
                Err(io::Error::last_os_error())
            } else if n == 0 {
                Err(io::ErrorKind::WriteZero.into())
            } else {
                Ok(n as usize)
            }
        }) {
            Ok(Ok(n)) => bytes = &bytes[n..],
            Ok(Err(e)) => return Err(e),
            Err(_) => {}
        }
    }
    Ok(())
}

async fn foreground_input(
    mut input: tonic::Streaming<nestlet_protocol::v3::RunInput>,
    mut writer: Option<AsyncFd<OwnedFd>>,
    terminal: bool,
    stdin: bool,
) -> Result<(), &'static str> {
    use nestlet_protocol::v3::run_input::Input;
    let mut unwanted = false;
    while let Some(message) = input.message().await.map_err(|_| "input stream failed")? {
        match message.input {
            Some(Input::Stdin(bytes)) if stdin && bytes.len() <= FRAME => {
                let Some(fd) = &writer else {
                    return Err("stdin is closed");
                };
                if unwanted {
                    continue;
                }
                match write_pipe(fd, &bytes).await {
                    Ok(()) => {}
                    // The process closed its input or ended, which is not a failure: what the
                    // client still sends is discarded.
                    Err(e) if !terminal && e.kind() == io::ErrorKind::BrokenPipe => unwanted = true,
                    Err(_) => return Err("stdin write failed"),
                }
            }
            Some(Input::Eof(true)) => {
                if terminal {
                    if let Some(fd) = &writer {
                        write_pipe(fd, &[4]).await.map_err(|_| "stdin EOF failed")?;
                    }
                } else {
                    writer = None;
                }
            }
            Some(Input::Resize(size)) if terminal && valid_size(&size) => {
                if let Some(fd) = &writer {
                    resize(fd.get_ref().as_raw_fd(), &size)
                        .map_err(|_| "terminal resize failed")?;
                }
            }
            _ => return Err("invalid foreground input"),
        }
    }
    Ok(())
}

fn pipe<T: AsRawFd>(pipe: T) -> io::Result<AsyncFd<OwnedFd>> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { AsyncFd::register(OwnedFd::from_raw_fd(fd))? })
}

async fn read_pipe(pipe: &AsyncFd<OwnedFd>) -> io::Result<Vec<u8>> {
    loop {
        let mut ready = pipe.readable().await?;
        match ready.try_io(|inner| {
            let mut bytes = vec![0; FRAME];
            let n = unsafe {
                libc::read(
                    inner.get_ref().as_raw_fd(),
                    bytes.as_mut_ptr().cast(),
                    bytes.len(),
                )
            };
            if n < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::EIO) {
                    return Ok(Vec::new());
                }
                return Err(error);
            }
            bytes.truncate(n as usize);
            Ok(bytes)
        }) {
            Ok(result) => return result,
            Err(_) => continue,
        }
    }
}

async fn await_spawn(
    task: &mut tokio::task::JoinHandle<io::Result<std::process::Child>>,
    deadline: tokio::time::Instant,
) -> Result<
    Result<io::Result<std::process::Child>, tokio::task::JoinError>,
    tokio::time::error::Elapsed,
> {
    tokio::time::timeout_at(deadline, task).await
}

async fn finish_workspace_spawn(
    mut task: tokio::task::JoinHandle<io::Result<std::process::Child>>,
    deadline: tokio::time::Instant,
    ack: oneshot::Sender<Result<ProcessStream, Box<Status>>>,
) -> Option<(
    Result<io::Result<std::process::Child>, tokio::task::JoinError>,
    oneshot::Sender<Result<ProcessStream, Box<Status>>>,
)> {
    match await_spawn(&mut task, deadline).await {
        Ok(result) => Some((result, ack)),
        Err(_) => {
            let _ = ack.send(Err(Status::unavailable(
                "workspace start uncertain: spawn timed out",
            )
            .into()));
            if let Ok(Ok(child)) = task.await {
                terminate_uncertain(child, GRACE).await;
            }
            None
        }
    }
}

async fn terminate_uncertain(mut child: std::process::Child, timeout: Duration) {
    let _ = signal_group(child.id(), libc::SIGKILL);
    let mut reap = tokio::task::spawn_blocking(move || child.wait());
    // On timeout the blocking task retains the unreaped child until wait completes.
    let _ = tokio::time::timeout(timeout, &mut reap).await;
}

fn observed(pid: u32) -> io::Result<bool> {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { info.si_pid() } != 0)
    }
}

/// Whether a live process other than the group leader belongs to its group.
///
/// The unreaped leader is excluded because it keeps counting as a group member
/// after it exits. Once no other member exists, none can appear, so a pending
/// kill grace has nothing left to clean up. Any read failure is treated as
/// "members remain" so the grace period is kept.
fn group_has_other_members(leader: u32) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == leader {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue; // The process exited while scanning.
        };
        // Fields after the last ')' are: state, ppid, pgrp.
        let Some(rest) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
            return true;
        };
        let mut fields = rest.split_whitespace();
        let (state, _ppid, pgrp) = (fields.next(), fields.next(), fields.next());
        match (state, pgrp.and_then(|p| p.parse::<u32>().ok())) {
            (Some("Z" | "X"), _) => {}
            (Some(_), Some(group)) if group == leader => return true,
            (Some(_), Some(_)) => {}
            _ => return true,
        }
    }
    false
}

/// A descriptor that becomes readable when `pid` exits, so that the loop does not wait for its next
/// tick. `None` on a kernel without pidfds (before 5.3).
fn exit_notice(pid: u32) -> Option<AsyncFd<OwnedFd>> {
    // The kernel creates every pidfd close-on-exec.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return None;
    }
    unsafe { AsyncFd::register(OwnedFd::from_raw_fd(fd as i32)) }.ok()
}

// The leader remains unreaped until after the final signal, reserving its group ID.
#[cfg(not(test))]
fn signal_group(pid: u32, signal: i32) -> io::Result<()> {
    if unsafe { libc::kill(-(pid as i32), signal) } == 0 {
        Ok(())
    } else {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(error)
        }
    }
}

#[cfg(test)]
fn signal_group(_pid: u32, _signal: i32) -> io::Result<()> {
    tests::SIGNALS.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/unit/process.rs"]
mod tests;

impl Processes {
    pub(crate) async fn start(
        self: &Arc<Self>,
        request: v3::StartRequest,
    ) -> Result<ProcessStream, Box<Status>> {
        self.start_inner(request, None, None).await
    }

    pub(crate) async fn start_workspace(
        self: &Arc<Self>,
        context: super::workspace::WorkspaceContext,
    ) -> Result<ProcessStream, Box<Status>> {
        let request = context.request.clone();
        self.start_inner(request, Some(context), None).await
    }

    pub(crate) async fn run_workspace(
        self: &Arc<Self>,
        context: super::workspace::WorkspaceContext,
        stdin: bool,
        terminal: Option<nestlet_protocol::v3::TerminalSize>,
        statistics: bool,
        input: tonic::Streaming<nestlet_protocol::v3::RunInput>,
    ) -> Result<ProcessStream, Box<Status>> {
        let request = context.request.clone();
        self.start_inner(
            request,
            Some(context),
            Some(Foreground {
                stdin,
                terminal,
                statistics,
                identity: None,
                input,
            }),
        )
        .await
    }

    /// A foreground process in the guest's own root, as `identity` when one is given.
    pub(crate) async fn run_guest(
        self: &Arc<Self>,
        request: v3::StartRequest,
        identity: Option<(u32, u32, Vec<u32>)>,
        stdin: bool,
        terminal: Option<nestlet_protocol::v3::TerminalSize>,
        input: tonic::Streaming<nestlet_protocol::v3::RunInput>,
    ) -> Result<ProcessStream, Box<Status>> {
        self.start_inner(
            request,
            None,
            Some(Foreground {
                stdin,
                terminal,
                statistics: false,
                identity,
                input,
            }),
        )
        .await
    }

    async fn start_inner(
        self: &Arc<Self>,
        request: v3::StartRequest,
        context: Option<super::workspace::WorkspaceContext>,
        foreground: Option<Foreground>,
    ) -> Result<ProcessStream, Box<Status>> {
        if request.argv.is_empty()
            || request.argv[0].is_empty()
            || request.cwd.as_deref().unwrap_or("").is_empty()
        {
            return Err(Status::invalid_argument("argv and cwd are required").into());
        }
        let (id, permit, mut requests) = self.register()?;
        #[cfg(test)]
        let spawn_gate = self.spawn_gate.lock().unwrap().take();
        let (ack, result) = oneshot::channel();
        let processes = Arc::clone(self);
        tokio::spawn(async move {
            let mut command = Command::new(&request.argv[0]);
            command
                .args(&request.argv[1..])
                .env_clear()
                .stdin(Stdio::null());
            if foreground
                .as_ref()
                .and_then(|f| f.terminal.as_ref())
                .is_none()
            {
                command.process_group(0);
            }
            if context.is_none() {
                command.current_dir(request.cwd.as_deref().unwrap_or(""));
            }
            if let Some((uid, gid, groups)) = foreground.as_ref().and_then(|f| f.identity.clone()) {
                // Supplementary groups, then group, then user: the order that stays permitted.
                unsafe {
                    command.pre_exec(move || {
                        if libc::setgroups(groups.len(), groups.as_ptr()) != 0
                            || libc::setgid(gid) != 0
                            || libc::setuid(uid) != 0
                        {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
            }
            for entry in request.env {
                command.env(entry.key, entry.value);
            }
            if request.ignore_output {
                command.stdout(Stdio::null()).stderr(Stdio::null());
            } else {
                command.stdout(Stdio::piped()).stderr(Stdio::piped());
            }
            let mut master = None;
            if let Some(size) = foreground.as_ref().and_then(|f| f.terminal.as_ref()) {
                match terminal(&mut command, size) {
                    Ok(fd) => master = Some(fd),
                    Err(_) => {
                        if let Ok(mut running) = processes.running.lock() {
                            running.remove(&id);
                        }
                        let _ = ack.send(Err(Status::internal("terminal setup failed").into()));
                        return;
                    }
                }
            } else if foreground.as_ref().is_some_and(|f| f.stdin) {
                command.stdin(Stdio::piped());
            }
            let statistics = foreground.as_ref().is_some_and(|f| f.statistics);
            let keeper_root = context
                .as_ref()
                .filter(|_| statistics)
                .map(|c| c.root.clone());
            let keeper = keeper_root.as_ref().map(|_| Arc::new(Mutex::new(None)));
            let spawn_keeper = keeper.clone();
            let mut observer = None;
            let mut gate = None;
            if let Some(context) = context {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                let setup = async {
                    let observer = super::exec_observer::ExecObserver::subscribe(deadline).await?;
                    let (parent, child) = UnixStream::pair()?;
                    parent.set_nonblocking(true)?;
                    let parent = tokio::net::UnixStream::from_std(parent)?;
                    let cwd =
                        std::ffi::CString::new(request.cwd.as_deref().unwrap_or("").as_bytes())
                            .map_err(|_| {
                                io::Error::new(io::ErrorKind::InvalidInput, "cwd contains NUL")
                            })?;
                    let root = context.root;
                    let uid = context.uid;
                    let gid = context.gid;
                    let groups = context.groups;
                    unsafe {
                        command.pre_exec(move || {
                            let fd = child.as_raw_fd();
                            let pid = if statistics {
                                keeper::observed_pid()?
                            } else {
                                libc::getpid() as u32
                            }
                            .to_ne_bytes();
                            let mut written = 0;
                            while written < pid.len() {
                                let n = libc::write(
                                    fd,
                                    pid.as_ptr().add(written).cast(),
                                    pid.len() - written,
                                );
                                if n < 0 {
                                    let error = io::Error::last_os_error();
                                    if error.raw_os_error() == Some(libc::EINTR) {
                                        continue;
                                    }
                                    return Err(error);
                                }
                                if n == 0 {
                                    return Err(io::Error::from_raw_os_error(libc::EPIPE));
                                }
                                written += n as usize;
                            }
                            let mut release = 0u8;
                            loop {
                                let n = libc::read(fd, (&mut release as *mut u8).cast(), 1);
                                if n < 0 {
                                    let error = io::Error::last_os_error();
                                    if error.raw_os_error() == Some(libc::EINTR) {
                                        continue;
                                    }
                                    return Err(error);
                                }
                                if n != 1 || release != 1 {
                                    return Err(io::Error::from_raw_os_error(libc::EPIPE));
                                }
                                break;
                            }
                            environment::mount_workspace(root.as_c_str())?;
                            environment::own_stdio(uid)?;
                            if statistics {
                                environment::restrict_bounding()?;
                            }
                            if libc::chroot(c".".as_ptr()) != 0
                                || libc::chdir(cwd.as_ptr()) != 0
                                || libc::setgroups(groups.len(), groups.as_ptr()) != 0
                                || libc::setgid(gid) != 0
                                || libc::setuid(uid) != 0
                            {
                                return Err(io::Error::last_os_error());
                            }
                            if statistics {
                                environment::restrict_effective(uid)?;
                            }
                            Ok(())
                        });
                    }
                    Ok::<_, io::Error>((observer, parent, deadline))
                }
                .await;
                match setup {
                    Ok(value) => {
                        observer = Some(value.0);
                        gate = Some((value.1, value.2));
                    }
                    Err(error) => {
                        if let Ok(mut running) = processes.running.lock() {
                            running.remove(&id);
                        }
                        let _ = ack.send(Err(Status::unavailable(format!(
                            "workspace observation unavailable: {error}"
                        ))
                        .into()));
                        return;
                    }
                }
            }
            let mut spawned_task = tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if let Some((entered, release)) = spawn_gate {
                    let _ = entered.send(());
                    let _ = release.recv();
                }
                if let (Some(root), Some(spawn_keeper)) = (keeper_root, spawn_keeper) {
                    std::thread::spawn(move || {
                        let guard = keeper::start(&root)?;
                        *spawn_keeper
                            .lock()
                            .map_err(|_| io::Error::other("keeper lock poisoned"))? = Some(guard);
                        command.spawn()
                    })
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("namespace thread panicked")))
                } else {
                    command.spawn()
                }
            });
            let mut correlation = None;
            if let Some((mut gate, deadline)) = gate {
                let mut bytes = [0u8; 4];
                let handshake = tokio::time::timeout_at(deadline, async {
                    gate.read_exact(&mut bytes).await?;
                    let pid = u32::from_ne_bytes(bytes);
                    let barrier = super::exec_observer::ExecObserver::barrier()?;
                    gate.write_all(&[1]).await?;
                    Ok::<_, io::Error>((pid, barrier))
                })
                .await;
                match handshake {
                    Ok(Ok(value)) => correlation = Some((value.0, value.1, deadline)),
                    result => {
                        drop(gate);
                        match await_spawn(&mut spawned_task, deadline).await {
                            Ok(Ok(Err(error))) => {
                                let _ = ack.send(Err(Status::invalid_argument(format!(
                                    "start failed: {error}"
                                ))
                                .into()));
                            }
                            Ok(Ok(Ok(child))) => {
                                let _ = ack.send(Err(Status::unavailable(format!(
                                    "workspace start uncertain: gate {result:?}"
                                ))
                                .into()));
                                terminate_uncertain(child, GRACE).await;
                            }
                            Ok(Err(error)) => {
                                let _ = ack.send(Err(Status::unavailable(format!(
                                    "workspace start uncertain: task {error}"
                                ))
                                .into()));
                            }
                            Err(_) => {
                                let _ = ack.send(Err(Status::unavailable(format!(
                                    "workspace start uncertain: gate {result:?}"
                                ))
                                .into()));
                                if let Ok(Ok(child)) = spawned_task.await {
                                    terminate_uncertain(child, GRACE).await;
                                }
                            }
                        }
                        if let Ok(mut running) = processes.running.lock() {
                            running.remove(&id);
                        }
                        return;
                    }
                }
            }
            let (spawned, ack) = if let Some((_, _, deadline)) = correlation {
                match finish_workspace_spawn(spawned_task, deadline, ack).await {
                    Some(result) => result,
                    None => {
                        if let Ok(mut running) = processes.running.lock() {
                            running.remove(&id);
                        }
                        return;
                    }
                }
            } else {
                (spawned_task.await, ack)
            };
            let mut child = match spawned {
                Ok(Ok(child)) => child,
                result => {
                    let status = match result {
                        Ok(Err(error)) => {
                            Status::invalid_argument(format!("start failed: {error}"))
                        }
                        Err(error) => {
                            Status::unavailable(format!("start task outcome uncertain: {error}"))
                        }
                        Ok(Ok(_)) => unreachable!(),
                    };
                    if let Ok(mut running) = processes.running.lock() {
                        running.remove(&id);
                    }
                    let _ = ack.send(Err(status.into()));
                    return;
                }
            };
            let pid = child.id();
            if let Some((expected, barrier, deadline)) = correlation {
                let result = if pid == expected {
                    observer
                        .as_ref()
                        .unwrap()
                        .observe(pid, barrier, deadline)
                        .await
                } else {
                    Err(io::Error::other("workload PID changed"))
                };
                if !matches!(result, Ok(true)) {
                    let _ = ack.send(Err(Status::unavailable(format!(
                        "workload exec uncertain: {result:?}"
                    ))
                    .into()));
                    terminate_uncertain(child, GRACE).await;
                    if let Ok(mut running) = processes.running.lock() {
                        running.remove(&id);
                    }
                    return;
                }
            }
            let terminal = master.is_some();
            let writer = if let Some(fd) = master.as_ref() {
                fd.try_clone().and_then(pipe).map(Some)
            } else {
                child.stdin.take().map(pipe).transpose()
            };
            let stdout = if let Some(fd) = master {
                pipe(fd).map(Some)
            } else {
                child.stdout.take().map(pipe).transpose()
            };
            let stderr = child.stderr.take().map(pipe).transpose();
            let writer = match writer {
                Ok(writer) => writer,
                Err(_) => {
                    let _ = ack.send(Err(Status::internal("prepare input failed").into()));
                    terminate_uncertain(child, GRACE).await;
                    if let Ok(mut running) = processes.running.lock() {
                        running.remove(&id);
                    }
                    return;
                }
            };
            let (stdout, stderr) = match (stdout, stderr) {
                (Ok(stdout), Ok(stderr)) => (stdout, stderr),
                (stdout, stderr) => {
                    let error = stdout.err().or_else(|| stderr.err()).unwrap();
                    let _ = ack.send(Err(
                        Status::internal(format!("prepare output: {error}")).into()
                    ));
                    let _ = signal_group(pid, libc::SIGKILL);
                    loop {
                        match observed(pid) {
                            Ok(true) => {
                                let _ = child.wait();
                                break;
                            }
                            Err(_) => break,
                            Ok(false) => tokio::time::sleep(POLL).await,
                        }
                    }
                    if let Ok(mut running) = processes.running.lock() {
                        running.remove(&id);
                    }
                    return;
                }
            };
            let (events, receiver) = mpsc::channel(QUEUE + 1);
            let terminal_slot = events
                .clone()
                .reserve_owned()
                .await
                .expect("empty event queue");
            events
                .try_send(Ok(event(Event::Started(v3::Started { id }))))
                .expect("empty event queue");
            let _ = ack.send(Ok(ProcessStream {
                events: ReceiverStream::new(receiver),
                permit: Some(permit),
            }));
            let backpressure = foreground.is_some();
            let mut input_task = foreground.map(|foreground| {
                tokio::spawn(foreground_input(
                    foreground.input,
                    writer,
                    terminal,
                    foreground.stdin,
                ))
            });
            let mut stdout = stdout;
            let mut stderr = stderr;
            // The child is unreaped, so an exit that already happened makes it readable at once.
            let mut exit_notice = exit_notice(pid);
            let tick = POLL;
            #[cfg(test)]
            let tick = processes.tick.unwrap_or(tick);
            #[cfg(test)]
            if processes.without_pidfd {
                exit_notice = None;
            }
            let mut exited = false;
            let mut draining = None;
            let mut read_after_exit = 0;
            let mut killing = None;
            let mut confirmation_deadline = None;
            let mut stopping = false;
            let mut signal_failed = false;
            let mut waiters = Vec::new();
            let mut failure = None;
            loop {
                let can_read = !backpressure || events.capacity() > 0;
                tokio::select! {
                    result = async { input_task.as_mut().unwrap().await }, if input_task.is_some() => {
                        input_task = None;
                        match result {
                            Ok(Ok(())) => {}
                            Ok(Err(message)) => failure = Some(message.into()),
                            Err(_) => failure = Some("input task failed".into()),
                        }
                    }
                    _ = events.closed(), if !stopping => {
                        stopping = true;
                        if let Err(e) = signal_group(pid, libc::SIGTERM) { signal_failed = true; failure = Some(format!("termination: {e}")); }
                        killing = Some(tokio::time::Instant::now() + GRACE);
                    }
                    Some(reply) = requests.recv() => {
                        if waiters.len() == QUEUE {
                            let _ = reply.send(false);
                        } else {
                            waiters.push(reply);
                            if !stopping {
                                stopping = true;
                                if let Err(e) = signal_group(pid, libc::SIGTERM) { signal_failed = true; failure = Some(format!("termination: {e}")); }
                                killing = Some(tokio::time::Instant::now() + GRACE);
                            }
                        }
                    }
                    result = async { read_pipe(stdout.as_ref().unwrap()).await }, if stdout.is_some() && can_read => {
                        match result {
                            Ok(bytes) if bytes.is_empty() => stdout = None,
                            Ok(bytes) => {
                                if exited { read_after_exit += bytes.len(); }
                                if events.try_send(Ok(event(Event::Stdout(bytes)))).is_err() { failure = Some("stdout consumer is too slow or disconnected".into()); }
                            }
                            Err(e) => { stdout = None; failure = Some(format!("stdout: {e}")); }
                        }
                    }
                    result = async { read_pipe(stderr.as_ref().unwrap()).await }, if stderr.is_some() && can_read => {
                        match result {
                            Ok(bytes) if bytes.is_empty() => stderr = None,
                            Ok(bytes) => {
                                if exited { read_after_exit += bytes.len(); }
                                if events.try_send(Ok(event(Event::Stderr(bytes)))).is_err() { failure = Some("stderr consumer is too slow or disconnected".into()); }
                            }
                            Err(e) => { stderr = None; failure = Some(format!("stderr: {e}")); }
                        }
                    }
                    // Read again as soon as the consumer frees a slot, not at the next poll.
                    // A closed queue returns an error, which disables this branch.
                    Ok(_) = events.reserve(), if !can_read => {}
                    // Once only: a traced child is readable before `waitid` reports it, and waking
                    // again would spin. The tick covers the rest.
                    _ = async { exit_notice.as_ref().unwrap().readable().await.map(drop) }, if !exited && exit_notice.is_some() => {
                        exit_notice = None;
                    }
                    _ = tokio::time::sleep(tick) => {}
                }
                if failure.is_some() {
                    stdout = None;
                    stderr = None;
                    if !stopping {
                        stopping = true;
                        if let Err(e) = signal_group(pid, libc::SIGTERM) {
                            signal_failed = true;
                            failure.get_or_insert_with(|| format!("termination: {e}"));
                        }
                        killing = Some(tokio::time::Instant::now() + GRACE);
                    }
                }
                if !exited {
                    match observed(pid) {
                        Ok(true) => {
                            exited = true;
                            draining = Some(tokio::time::Instant::now() + DRAIN);
                        }
                        Ok(false) => {}
                        Err(e) => {
                            failure.get_or_insert_with(|| format!("cannot observe exit: {e}"));
                            break;
                        }
                    }
                }
                // A client that is not reading must not cost the command its own output. Past what
                // the command could leave, only other processes write, and the deadline stands.
                if exited && !can_read && !stopping && read_after_exit <= LEFTOVER {
                    draining = Some(tokio::time::Instant::now() + DRAIN);
                }
                if exited && killing.is_some() && !group_has_other_members(pid) {
                    killing = None;
                }
                if killing.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                    if let Err(e) = signal_group(pid, libc::SIGKILL) {
                        signal_failed = true;
                        failure.get_or_insert_with(|| format!("termination: {e}"));
                    }
                    killing = None;
                    confirmation_deadline = Some(tokio::time::Instant::now() + GRACE);
                }
                if !exited
                    && confirmation_deadline.is_some_and(|d| tokio::time::Instant::now() >= d)
                {
                    for waiter in waiters.drain(..) {
                        let _ = waiter.send(false);
                    }
                    confirmation_deadline = None;
                }
                if exited
                    && killing.is_none()
                    && (stdout.is_none() && stderr.is_none()
                        || draining.is_some_and(|d| tokio::time::Instant::now() >= d))
                {
                    if stdout.is_some() || stderr.is_some() {
                        failure = Some("output incomplete: inherited pipe remained open".into());
                    }
                    break;
                }
            }
            if let Some(task) = input_task {
                task.abort();
            }
            // No signal may be sent after wait() releases the leader's PID.
            let result = if exited { child.wait().ok() } else { None };
            for waiter in waiters {
                let _ = waiter.send(result.is_some() && !signal_failed);
            }
            drop(requests);
            let terminal = if let Some(message) = failure {
                Event::OutputFailure(message)
            } else if let Some(status) = result {
                let outcome = status
                    .code()
                    .map(v3::exited::Outcome::Code)
                    .or_else(|| status.signal().map(v3::exited::Outcome::Signal));
                if let Some(outcome) = outcome {
                    Event::Exited(v3::Exited {
                        outcome: Some(outcome),
                    })
                } else {
                    Event::OutputFailure("unknown exit outcome".into())
                }
            } else {
                Event::OutputFailure("process outcome uncertain".into())
            };
            terminal_slot.send(Ok(event(terminal)));
            if let Ok(mut running) = processes.running.lock() {
                running.remove(&id);
            }
        });
        result
            .await
            .unwrap_or_else(|_| Err(Status::internal("start task failed").into()))
    }
}
