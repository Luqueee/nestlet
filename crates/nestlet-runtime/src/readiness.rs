use nestlet_vmm::Machine;
use std::io::{self, Read};
use std::os::unix::net::{UnixListener, UnixStream};
use std::thread;
use std::time::{Duration, Instant};

use nestlet_protocol::READY;
const POLL: Duration = Duration::from_millis(5);

pub(crate) fn wait(
    listener: &UnixListener,
    machine: &mut dyn Machine,
    timeout: Duration,
    backend: &str,
    wrap: impl FnOnce(UnixStream) -> io::Result<UnixStream>,
) -> io::Result<UnixStream> {
    let mut wrap = Some(wrap);
    listener.set_nonblocking(true)?;
    let started = Instant::now();
    let mut stream: Option<UnixStream> = None;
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
            match listener.accept() {
                Ok((connection, _)) => {
                    // Back to blocking mode first: some wrappers hand the socket to a thread.
                    connection.set_nonblocking(false)?;
                    let connection = (wrap.take().expect("accepted once"))(connection)?;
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
