use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

mod exec_observer;
pub(crate) mod process;
pub(crate) mod workspace;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, unix::AsyncFd};
use tonic::transport::server::Connected;

pub(crate) struct Port(AsyncFd<File>);
impl Connected for Port {
    type ConnectInfo = ();
    fn connect_info(&self) {}
}
impl AsyncRead for Port {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            let mut ready = std::task::ready!(self.0.poll_read_ready(cx))?;
            match ready.try_io(|inner| {
                let bytes = buf.initialize_unfilled();
                // The descriptor remains owned by AsyncFd for the duration of this call.
                let n = unsafe {
                    libc::read(
                        inner.get_ref().as_raw_fd(),
                        bytes.as_mut_ptr().cast(),
                        bytes.len(),
                    )
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(Ok(n)) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(e)) => return Poll::Ready(Err(e)),
                Err(_) => continue,
            }
        }
    }
}
impl AsyncWrite for Port {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let mut ready = std::task::ready!(self.0.poll_write_ready(cx))?;
            match ready.try_io(|inner| {
                // The descriptor remains owned by AsyncFd for the duration of this call.
                let n = unsafe {
                    libc::write(inner.get_ref().as_raw_fd(), buf.as_ptr().cast(), buf.len())
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(result) => return Poll::Ready(result),
                Err(_) => continue,
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fn find_port() -> io::Result<Option<PathBuf>> {
    let ports = match fs::read_dir("/sys/class/virtio-ports") {
        Ok(ports) => ports,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    for port in ports {
        let port = port?;
        let name = match fs::read_to_string(port.path().join("name")) {
            Ok(name) => name,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if name == "nestlet.control\n" {
            let device = PathBuf::from("/dev").join(port.file_name());
            if device.exists() {
                return Ok(Some(device));
            }
        }
    }
    Ok(None)
}

pub(crate) async fn open_port() -> io::Result<Port> {
    let device = loop {
        if let Some(device) = find_port()? {
            break device;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(device)?;
    // The guest virtio port is a stable nonblocking descriptor owned by File.
    Ok(Port(unsafe { AsyncFd::register(file)? }))
}

pub(crate) fn platform() -> nestlet_protocol::v3::Platform {
    use nestlet_protocol::v3::{Arch, Os, Platform};
    #[cfg(target_arch = "x86_64")]
    let arch = Arch::Amd64;
    #[cfg(target_arch = "aarch64")]
    let arch = Arch::Arm64;
    Platform {
        os: Os::Linux as i32,
        arch: arch as i32,
    }
}
