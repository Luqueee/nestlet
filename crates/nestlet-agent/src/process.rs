use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::task::{Context, Poll};
use std::time::Duration;

use nestlet_protocol::v1::{self, process_event::Event};
use tokio::io::{AsyncReadExt, AsyncWriteExt, unix::AsyncFd};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_stream::{Stream, wrappers::ReceiverStream};
use tonic::Status;

mod environment;
mod keeper;

const MAX_PROCESSES: usize = 32;
const QUEUE: usize = 16;
const FRAME: usize = 8192;
const POLL: Duration = Duration::from_millis(20);
const GRACE: Duration = Duration::from_secs(1);
const DRAIN: Duration = Duration::from_secs(1);

struct Foreground {
    stdin: bool,
    terminal: Option<nestlet_protocol::v2::TerminalSize>,
    statistics: bool,
    input: tonic::Streaming<nestlet_protocol::v2::RunInput>,
}

pub(crate) fn valid_size(size: &nestlet_protocol::v2::TerminalSize) -> bool {
    (1..=u16::MAX as u32).contains(&size.rows) && (1..=u16::MAX as u32).contains(&size.cols)
}

fn resize(fd: i32, size: &nestlet_protocol::v2::TerminalSize) -> io::Result<()> {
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
    const DEVPTS_MAGIC: libc::c_long = 0x1cd1;
    std::fs::create_dir_all("/dev/pts")?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::statfs(c"/dev/pts".as_ptr(), info.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { info.assume_init() }.f_type == DEVPTS_MAGIC {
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
    size: &nestlet_protocol::v2::TerminalSize,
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
    mut input: tonic::Streaming<nestlet_protocol::v2::RunInput>,
    mut writer: Option<AsyncFd<OwnedFd>>,
    terminal: bool,
    stdin: bool,
) -> Result<(), &'static str> {
    use nestlet_protocol::v2::run_input::Input;
    while let Some(message) = input.message().await.map_err(|_| "input stream failed")? {
        match message.input {
            Some(Input::Stdin(bytes)) if stdin && bytes.len() <= FRAME => {
                if let Some(fd) = &writer {
                    write_pipe(fd, &bytes)
                        .await
                        .map_err(|_| "stdin write failed")?;
                } else {
                    return Err("stdin is closed");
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

pub(crate) struct Processes {
    next: AtomicU64,
    running: Mutex<HashMap<u64, mpsc::Sender<oneshot::Sender<bool>>>>,
    streams: Arc<Semaphore>,
    #[cfg(test)]
    spawn_gate: Mutex<Option<(oneshot::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
}

impl Default for Processes {
    fn default() -> Self {
        Self {
            next: AtomicU64::default(),
            running: Mutex::default(),
            streams: Arc::new(Semaphore::new(MAX_PROCESSES)),
            #[cfg(test)]
            spawn_gate: Mutex::default(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct ProcessStream {
    events: ReceiverStream<Result<v1::ProcessEvent, Status>>,
    permit: Option<OwnedSemaphorePermit>,
}

impl Stream for ProcessStream {
    type Item = Result<v1::ProcessEvent, Status>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let result = Pin::new(&mut self.events).poll_next(cx);
        if matches!(
            &result,
            Poll::Ready(
                None | Some(Err(_))
                    | Some(Ok(v1::ProcessEvent {
                        event: Some(Event::Exited(_) | Event::OutputFailure(_))
                    }))
            )
        ) {
            self.permit.take();
        }
        result
    }
}

#[cfg(test)]
impl ProcessStream {
    async fn recv(&mut self) -> Option<Result<v1::ProcessEvent, Status>> {
        tokio_stream::StreamExt::next(self).await
    }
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

fn event(event: Event) -> v1::ProcessEvent {
    v1::ProcessEvent { event: Some(event) }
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
#[path = "../tests/unit/process.rs"]
mod tests;

impl Processes {
    pub(crate) async fn start(
        self: &Arc<Self>,
        request: v1::StartRequest,
    ) -> Result<ProcessStream, Box<Status>> {
        self.start_inner(request, None, None).await
    }

    pub(crate) async fn start_workspace(
        self: &Arc<Self>,
        context: crate::workspace::WorkspaceContext,
    ) -> Result<ProcessStream, Box<Status>> {
        let request = context.request.clone();
        self.start_inner(request, Some(context), None).await
    }

    pub(crate) async fn run_workspace(
        self: &Arc<Self>,
        context: crate::workspace::WorkspaceContext,
        stdin: bool,
        terminal: Option<nestlet_protocol::v2::TerminalSize>,
        statistics: bool,
        input: tonic::Streaming<nestlet_protocol::v2::RunInput>,
    ) -> Result<ProcessStream, Box<Status>> {
        let request = context.request.clone();
        self.start_inner(
            request,
            Some(context),
            Some(Foreground {
                stdin,
                terminal,
                statistics,
                input,
            }),
        )
        .await
    }

    async fn start_inner(
        self: &Arc<Self>,
        request: v1::StartRequest,
        context: Option<crate::workspace::WorkspaceContext>,
        foreground: Option<Foreground>,
    ) -> Result<ProcessStream, Box<Status>> {
        if request.argv.is_empty() || request.argv[0].is_empty() || request.cwd.is_empty() {
            return Err(Status::invalid_argument("argv and cwd are required").into());
        }
        let permit = Arc::clone(&self.streams)
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("process stream limit reached"))?;
        let (stops, mut requests) = mpsc::channel::<oneshot::Sender<bool>>(QUEUE);
        let id = {
            let mut running = self
                .running
                .lock()
                .map_err(|_| Status::internal("process registry unavailable"))?;
            if running.len() >= MAX_PROCESSES {
                return Err(Status::resource_exhausted("process limit reached").into());
            }
            let id = self
                .next
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .map_err(|_| Status::resource_exhausted("process IDs exhausted"))?
                + 1;
            running.insert(id, stops);
            id
        };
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
                command.current_dir(&request.cwd);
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
                    let observer = crate::exec_observer::ExecObserver::subscribe(deadline).await?;
                    let (parent, child) = UnixStream::pair()?;
                    parent.set_nonblocking(true)?;
                    let parent = tokio::net::UnixStream::from_std(parent)?;
                    let cwd = std::ffi::CString::new(request.cwd.as_bytes()).map_err(|_| {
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
                            environment::mount_workspace(root.as_c_str(), statistics)?;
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
                    let barrier = crate::exec_observer::ExecObserver::barrier()?;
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
                .try_send(Ok(event(Event::Started(v1::Started { id }))))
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
            let mut exited = false;
            let mut draining = None;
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
                            Ok(bytes) => if events.try_send(Ok(event(Event::Stdout(bytes)))).is_err() { failure = Some("stdout consumer is too slow or disconnected".into()); },
                            Err(e) => { stdout = None; failure = Some(format!("stdout: {e}")); }
                        }
                    }
                    result = async { read_pipe(stderr.as_ref().unwrap()).await }, if stderr.is_some() && can_read => {
                        match result {
                            Ok(bytes) if bytes.is_empty() => stderr = None,
                            Ok(bytes) => if events.try_send(Ok(event(Event::Stderr(bytes)))).is_err() { failure = Some("stderr consumer is too slow or disconnected".into()); },
                            Err(e) => { stderr = None; failure = Some(format!("stderr: {e}")); }
                        }
                    }
                    _ = tokio::time::sleep(POLL) => {}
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
                    .map(v1::exited::Outcome::Code)
                    .or_else(|| status.signal().map(v1::exited::Outcome::Signal));
                if let Some(outcome) = outcome {
                    Event::Exited(v1::Exited {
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

    pub(crate) async fn stop(&self, id: u64) -> Result<v1::StopResponse, Box<Status>> {
        let sender = self
            .running
            .lock()
            .map_err(|_| Status::internal("process registry unavailable"))?
            .get(&id)
            .cloned()
            .ok_or_else(|| Status::not_found("execution not found"))?;
        let (reply, result) = oneshot::channel();
        sender
            .try_send(reply)
            .map_err(|_| Status::resource_exhausted("stop queue full or execution ended"))?;
        let confirmed = result
            .await
            .map_err(|_| Status::unavailable("termination outcome uncertain"))?;
        if !confirmed {
            return Err(Status::unavailable("termination outcome uncertain").into());
        }
        Ok(v1::StopResponse { confirmed })
    }
}
