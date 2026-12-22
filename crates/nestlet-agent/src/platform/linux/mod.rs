use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

mod exec_observer;
pub(crate) mod files;
pub(crate) mod mount;
pub(crate) mod network;
pub(crate) mod process;
pub(crate) mod workspace;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::runtime::Handle;
use tonic::transport::server::Connected;

/// The control port as an async byte stream.
///
/// The virtio console driver reports a port as hung up, and reads of an empty port as
/// end of file, until the host side has connected, and that can happen after the guest
/// opens it (Virtualization.framework connects late). tokio keeps a hang-up in a file
/// descriptor's readiness for good, so an `AsyncFd` on the port spins on `EAGAIN` and
/// starves the runtime once it has seen one. The port is therefore read and written with
/// blocking calls on two threads, which only ever see data, and an empty read before the
/// host connects is retried instead of being taken for the end of the stream.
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

/// How long to wait before reading again when the port reports nothing and no host.
const HOST_CONNECT_RETRY: Duration = Duration::from_millis(10);
/// Bytes buffered between the port threads and the async side, each way.
const BUFFER: usize = 64 * 1024;

fn start_bridge(file: File, handle: Handle) -> io::Result<Port> {
    let (near, far) = tokio::io::duplex(BUFFER);
    let (mut from_async, mut to_async) = {
        let (read, write) = tokio::io::split(far);
        (read, write)
    };
    let reader = file.try_clone()?;
    let reader_handle = handle.clone();
    std::thread::Builder::new()
        .name("control-port-read".into())
        .spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match (&reader).read(&mut buffer) {
                    Ok(0) => std::thread::sleep(HOST_CONNECT_RETRY),
                    Ok(n) => {
                        if reader_handle
                            .block_on(to_async.write_all(&buffer[..n]))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
        })?;
    std::thread::Builder::new()
        .name("control-port-write".into())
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
    let file = OpenOptions::new().read(true).write(true).open(device)?;
    start_bridge(file, Handle::current())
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

pub(crate) fn capabilities() -> Vec<i32> {
    use nestlet_protocol::v3::Capability;
    let all = vec![
        Capability::WorkspaceRoot as i32,
        Capability::WorkspaceProxyEnv as i32,
        Capability::Foreground as i32,
        Capability::GuestStatistics as i32,
        Capability::WorkspaceDns as i32,
        Capability::ResumableSession as i32,
        Capability::Files as i32,
        Capability::LanNetwork as i32,
        Capability::GuestForeground as i32,
        Capability::FilesystemMount as i32,
    ];
    // Test-only (`RUSTFLAGS='--cfg nestlet_hide_capability="foreground"'`): an agent that lacks a
    // capability image workloads need, to prove the boot validation of a prepared guest refuses it.
    #[cfg(nestlet_hide_capability = "foreground")]
    let all = all
        .into_iter()
        .filter(|c| *c != Capability::Foreground as i32)
        .collect();
    all
}
