use nestlet_vmm::Machine;
use nestlet_vmm::sys::{LocalListener, LocalStream};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt as _;
use std::thread;
use std::time::{Duration, Instant};

use nestlet_protocol::READY;
const POLL: Duration = Duration::from_millis(5);

/// Sent first to a restored machine. A guest agent that is in the middle of a control
/// session from before the memory image was taken reads it as an oversized HTTP/2 frame,
/// ends that session and announces readiness again.
static RESYNC: [u8; 24 * 1024] = [0xff; 24 * 1024];
/// How much of the old session's last words is skipped before readiness must appear.
const RESYNC_SKIP_LIMIT: usize = 256 * 1024;

/// Wait until the machine's control channel connects and send the resync bytes.
pub(crate) fn accept_resync(
    listener: &LocalListener,
    machine: &mut dyn Machine,
    timeout: Duration,
    backend: &str,
) -> io::Result<LocalStream> {
    listener.set_nonblocking(true)?;
    let started = Instant::now();
    loop {
        if let Some(status) = machine.exited()? {
            return Err(io::Error::other(format!(
                "{backend} exited before the control channel connected: {status}"
            )));
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.write_all(&RESYNC)?;
                stream.set_nonblocking(true)?;
                return Ok(stream);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if started.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "control channel did not connect",
            ));
        }
        thread::sleep(POLL);
    }
}

/// Send restore resynchronization without blocking past the startup deadline.
pub(crate) fn resync_connected(
    mut stream: LocalStream,
    machine: &mut dyn Machine,
    timeout: Duration,
    backend: &str,
) -> io::Result<LocalStream> {
    stream.set_nonblocking(true)?;
    let started = Instant::now();
    let mut sent = 0;
    while sent < RESYNC.len() {
        if let Some(status) = machine.exited()? {
            return Err(io::Error::other(format!(
                "{backend} exited before resynchronization: {status}"
            )));
        }
        if started.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "resynchronization deadline exceeded",
            ));
        }
        match stream.write(&RESYNC[sent..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "resynchronization channel disconnected",
                ));
            }
            Ok(count) => sent += count,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(stream)
}

/// Skip whatever the old session still sent and wait for the agent's readiness message.
pub(crate) fn wait_ready_after_resync(
    stream: &mut LocalStream,
    machine: &mut dyn Machine,
    timeout: Duration,
    backend: &str,
) -> io::Result<()> {
    let started = Instant::now();
    let mut seen: Vec<u8> = Vec::new();
    let mut skipped = 0;
    loop {
        if let Some(status) = machine.exited()? {
            return Err(io::Error::other(format!(
                "{backend} exited before readiness: {status}"
            )));
        }
        if started.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "readiness deadline exceeded after restore",
            ));
        }
        let mut buffer = [0; 4096];
        match stream.read(&mut buffer) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "readiness channel disconnected",
                ));
            }
            Ok(count) => {
                seen.extend_from_slice(&buffer[..count]);
                if let Some(at) = seen.windows(READY.len()).position(|w| w == READY) {
                    if seen.len() != at + READY.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unexpected bytes after readiness",
                        ));
                    }
                    return Ok(());
                }
                // Keep only a possible start of the message.
                let keep = READY.len() - 1;
                if seen.len() > keep {
                    skipped += seen.len() - keep;
                    seen.drain(..seen.len() - keep);
                }
                if skipped > RESYNC_SKIP_LIMIT {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "no readiness message after restore",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn wait(
    listener: &LocalListener,
    machine: &mut dyn Machine,
    timeout: Duration,
    backend: &str,
) -> io::Result<LocalStream> {
    listener.set_nonblocking(true)?;
    wait_inner(Some(listener), None, machine, timeout, backend)
}

pub(crate) fn wait_connected(
    stream: LocalStream,
    machine: &mut dyn Machine,
    timeout: Duration,
    backend: &str,
) -> io::Result<LocalStream> {
    stream.set_nonblocking(true)?;
    wait_inner(None, Some(stream), machine, timeout, backend)
}

fn wait_inner(
    listener: Option<&LocalListener>,
    mut stream: Option<LocalStream>,
    machine: &mut dyn Machine,
    timeout: Duration,
    backend: &str,
) -> io::Result<LocalStream> {
    let started = Instant::now();
    let mut received = 0;
    loop {
        if machine.guest_network_failed() {
            return Err(io::Error::other("guest network setup failed"));
        }
        if let Some(status) = machine.exited()? {
            return Err(io::Error::other(format!(
                "{backend} exited before readiness: {status}"
            )));
        }
        if started.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "readiness deadline exceeded",
            ));
        }
        if stream.is_none() {
            match listener
                .expect("listener is present until a connection is accepted")
                .accept()
            {
                Ok((connection, _)) => {
                    connection.set_nonblocking(true)?;
                    stream = Some(connection);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(connection) = stream.as_mut() {
            let mut buffer = [0; 128];
            match connection.read(&mut buffer) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "readiness channel disconnected",
                    ));
                }
                Ok(count) => {
                    if received + count > READY.len()
                        || buffer[..count] != READY[received..received + count]
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid readiness message",
                        ));
                    }
                    received += count;
                    if received == READY.len() {
                        if let Some(status) = machine.exited()? {
                            return Err(io::Error::other(format!(
                                "{backend} exited before readiness: {status}"
                            )));
                        }
                        return Ok(stream.take().unwrap());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        thread::sleep(POLL.min(timeout.saturating_sub(started.elapsed())));
    }
}
