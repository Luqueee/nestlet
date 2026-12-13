//! Guest-root process execution on macOS: start, output, exit and bounded termination.
//!
//! Each process leads its own process group; termination is SIGTERM to the group, then
//! SIGKILL after a grace period, and the exit is confirmed only once the leader is
//! reaped. There is no workspace root, terminal, stdin or user switching.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use crate::process::{ProcessStream, Processes, QUEUE, event};
use nestlet_protocol::v3::{self, process_event::Event};
use tokio::io::unix::AsyncFd;
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;

const FRAME: usize = 8192;
const POLL: Duration = Duration::from_millis(20);
const GRACE: Duration = Duration::from_secs(1);
const DRAIN: Duration = Duration::from_secs(1);

#[cfg(test)]
#[path = "../../../tests/unit/macos_process.rs"]
mod tests;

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
                return Err(io::Error::last_os_error());
            }
            bytes.truncate(n as usize);
            Ok(bytes)
        }) {
            Ok(result) => return result,
            Err(_) => continue,
        }
    }
}

/// Whether the child has exited, without reaping it: the leader stays unreaped, and its
/// group ID reserved, until after the final signal.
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
        Ok(info.si_pid != 0)
    }
}

/// Whether a live process other than the group leader belongs to its group.
///
/// The unreaped leader keeps being listed after it exits, so it is excluded, and so is
/// any other zombie. Once no other member exists none can appear, so a pending kill grace
/// has nothing left to clean up. Any failure to list is treated as "members remain" so
/// the grace period is kept.
fn group_has_other_members(leader: u32) -> bool {
    const CAPACITY: usize = 1024;
    let mut pids = [0 as libc::pid_t; CAPACITY];
    // The size is in bytes; the result is the number of process IDs listed.
    let listed = unsafe {
        libc::proc_listpgrppids(
            leader as libc::pid_t,
            pids.as_mut_ptr().cast(),
            size_of_val(&pids) as libc::c_int,
        )
    };
    if listed < 0 {
        return true;
    }
    let listed = listed as usize;
    if listed >= CAPACITY {
        return true;
    }
    for &pid in &pids[..listed] {
        if pid as u32 == leader {
            continue;
        }
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdshortinfo>::uninit();
        let size = size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
        let read = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDT_SHORTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if read != size {
            continue; // The process exited while scanning.
        }
        if unsafe { info.assume_init() }.pbsi_status != libc::SZOMB {
            return true;
        }
    }
    false
}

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

impl Processes {
    pub(crate) async fn start(
        self: &Arc<Self>,
        request: v3::StartRequest,
    ) -> Result<ProcessStream, Box<Status>> {
        if request.argv.is_empty()
            || request.argv[0].is_empty()
            || request.cwd.as_deref().unwrap_or("").is_empty()
        {
            return Err(Status::invalid_argument("argv and cwd are required").into());
        }
        let (id, permit, mut requests) = self.register()?;
        let (ack, result) = oneshot::channel();
        let processes = Arc::clone(self);
        tokio::spawn(async move {
            let forget = || {
                if let Ok(mut running) = processes.running.lock() {
                    running.remove(&id);
                }
            };
            let mut command = Command::new(&request.argv[0]);
            command
                .args(&request.argv[1..])
                .env_clear()
                .stdin(Stdio::null())
                .process_group(0)
                .current_dir(request.cwd.as_deref().unwrap_or(""));
            for entry in request.env {
                command.env(entry.key, entry.value);
            }
            if request.ignore_output {
                command.stdout(Stdio::null()).stderr(Stdio::null());
            } else {
                command.stdout(Stdio::piped()).stderr(Stdio::piped());
            }
            let mut child = match tokio::task::spawn_blocking(move || command.spawn()).await {
                Ok(Ok(child)) => child,
                Ok(Err(error)) => {
                    forget();
                    let _ = ack.send(Err(Status::invalid_argument(format!(
                        "start failed: {error}"
                    ))
                    .into()));
                    return;
                }
                Err(error) => {
                    forget();
                    let _ = ack.send(Err(Status::unavailable(format!(
                        "start task outcome uncertain: {error}"
                    ))
                    .into()));
                    return;
                }
            };
            let pid = child.id();
            let stdout = child.stdout.take().map(pipe).transpose();
            let stderr = child.stderr.take().map(pipe).transpose();
            let (stdout, stderr) = match (stdout, stderr) {
                (Ok(stdout), Ok(stderr)) => (stdout, stderr),
                (stdout, stderr) => {
                    let error = stdout.err().or_else(|| stderr.err()).unwrap();
                    let _ = ack.send(Err(
                        Status::internal(format!("prepare output: {error}")).into()
                    ));
                    let _ = signal_group(pid, libc::SIGKILL);
                    let _ = tokio::task::spawn_blocking(move || child.wait()).await;
                    forget();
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
            let mut stdout = stdout;
            let mut stderr = stderr;
            let mut exited = false;
            let mut draining = None;
            let mut killing = None;
            let mut confirmation_deadline = None;
            let mut stopping = false;
            let mut signal_failed = false;
            let mut waiters: Vec<oneshot::Sender<bool>> = Vec::new();
            let mut failure: Option<String> = None;
            loop {
                tokio::select! {
                    _ = events.closed(), if !stopping => {
                        stopping = true;
                        if let Err(e) = signal_group(pid, libc::SIGTERM) {
                            signal_failed = true;
                            failure = Some(format!("termination: {e}"));
                        }
                        killing = Some(tokio::time::Instant::now() + GRACE);
                    }
                    Some(reply) = requests.recv() => {
                        if waiters.len() == QUEUE {
                            let _ = reply.send(false);
                        } else {
                            waiters.push(reply);
                            if !stopping {
                                stopping = true;
                                if let Err(e) = signal_group(pid, libc::SIGTERM) {
                                    signal_failed = true;
                                    failure = Some(format!("termination: {e}"));
                                }
                                killing = Some(tokio::time::Instant::now() + GRACE);
                            }
                        }
                    }
                    result = async { read_pipe(stdout.as_ref().unwrap()).await }, if stdout.is_some() => {
                        match result {
                            Ok(bytes) if bytes.is_empty() => stdout = None,
                            Ok(bytes) => if events.try_send(Ok(event(Event::Stdout(bytes)))).is_err() {
                                failure = Some("stdout consumer is too slow or disconnected".into());
                            },
                            Err(e) => { stdout = None; failure = Some(format!("stdout: {e}")); }
                        }
                    }
                    result = async { read_pipe(stderr.as_ref().unwrap()).await }, if stderr.is_some() => {
                        match result {
                            Ok(bytes) if bytes.is_empty() => stderr = None,
                            Ok(bytes) => if events.try_send(Ok(event(Event::Stderr(bytes)))).is_err() {
                                failure = Some("stderr consumer is too slow or disconnected".into());
                            },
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
            forget();
        });
        result
            .await
            .unwrap_or_else(|_| Err(Status::internal("start task failed").into()))
    }
}
