//! The control stream: the agent connects out to the host over a virtio socket, so it
//! never depends on the host being ready first. The host helper listens on the port
//! before the machine starts, and a connect that finds no listener fails at once, so a
//! plain retry loop covers every ordering.
//!
//! The stream is read and written with blocking calls on two threads, as on Linux, so
//! the async side only ever sees data; an end of stream (the host closed the control
//! connection) ends the reader and the async side then sees the end of the stream too.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::runtime::Handle;
use tonic::transport::server::Connected;

/// `VMADDR_CID_HOST`: the host's context ID.
const HOST_CID: u32 = 2;
/// Must equal `nestlet_protocol::VSOCK_CONTROL_PORT`, which the helper listens on.
const CONTROL_PORT: u32 = nestlet_protocol::VSOCK_CONTROL_PORT;
const RETRY: Duration = Duration::from_millis(100);
const BUFFER: usize = 64 * 1024;

pub(crate) struct Port(DuplexStream);

impl Connected for Port {
    type ConnectInfo = ();
    fn connect_info(&self) {}
}

impl AsyncRead for Port {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Port {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// One attempt to connect to the host's control port.
fn connect() -> io::Result<OwnedFd> {
    let descriptor = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM, 0) };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { OwnedFd::from_raw_fd(descriptor) };
    let address = libc::sockaddr_vm {
        svm_len: size_of::<libc::sockaddr_vm>() as u8,
        svm_family: libc::AF_VSOCK as libc::sa_family_t,
        svm_reserved1: 0,
        svm_port: CONTROL_PORT,
        svm_cid: HOST_CID,
    };
    let result = unsafe {
        libc::connect(
            descriptor,
            (&raw const address).cast(),
            size_of::<libc::sockaddr_vm>() as libc::socklen_t,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(socket)
}

fn bridge(socket: OwnedFd, handle: Handle) -> io::Result<Port> {
    let (near, far) = tokio::io::duplex(BUFFER);
    let (mut from_async, mut to_async) = tokio::io::split(far);
    let file = File::from(socket);
    let reader = file.try_clone()?;
    let reader_handle = handle.clone();
    std::thread::Builder::new()
        .name("control-vsock-read".into())
        .spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match (&reader).read(&mut buffer) {
                    // The host closed the control stream: shutting the write half down
                    // ends the async side's reads (dropping it alone would not, because
                    // the other half stays alive in the writer thread).
                    Ok(0) => break,
                    Ok(n) => {
                        if reader_handle
                            .block_on(to_async.write_all(&buffer[..n]))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = reader_handle.block_on(to_async.shutdown());
        })?;
    std::thread::Builder::new()
        .name("control-vsock-write".into())
        .spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match handle.block_on(from_async.read(&mut buffer)) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if (&file).write_all(&buffer[..n]).is_err() {
                            return;
                        }
                    }
                }
            }
        })?;
    Ok(Port(near))
}

/// Connect to the host, retrying until it accepts.
pub(crate) async fn open_port() -> io::Result<Port> {
    let socket = loop {
        match tokio::task::spawn_blocking(connect)
            .await
            .map_err(io::Error::other)?
        {
            Ok(socket) => break socket,
            Err(_) => tokio::time::sleep(RETRY).await,
        }
    };
    bridge(socket, Handle::current())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[tokio::test]
    async fn the_port_carries_bytes_both_ways_and_ends_when_the_host_closes() {
        let (host, guest) = UnixStream::pair().unwrap();
        let mut port = bridge(OwnedFd::from(guest), Handle::current()).unwrap();
        let mut host = tokio::task::spawn_blocking(move || {
            (&host).write_all(b"host to guest").unwrap();
            host
        })
        .await
        .unwrap();
        let mut received = [0u8; 13];
        port.read_exact(&mut received).await.unwrap();
        assert_eq!(&received, b"host to guest");

        port.write_all(b"guest to host").await.unwrap();
        host = tokio::task::spawn_blocking(move || {
            let mut received = [0u8; 13];
            (&host).read_exact(&mut received).unwrap();
            assert_eq!(&received, b"guest to host");
            host
        })
        .await
        .unwrap();

        drop(host);
        let mut rest = Vec::new();
        port.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
    }
}
