use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use crate::Platform;
use hyper_util::rt::TokioIo;
use nestlet_protocol::{
    TRANSITION, VERSION,
    v3::{
        Arch, Capability, ConfigureNetworkRequest, MountFilesystemRequest, NegotiateRequest, Os,
        ProcessRoot, control_client::ControlClient,
    },
};
use nestlet_vmm::sys::LocalStream;
use tokio::io::AsyncWriteExt;
#[cfg(windows)]
use tokio::net::TcpStream as TokioStream;
#[cfg(unix)]
use tokio::net::UnixStream as TokioStream;
use tonic::transport::{Channel, Endpoint};

#[derive(Debug)]
pub(crate) struct GuestSession {
    pub(crate) channel: Channel,
    pub(crate) runtime: tokio::runtime::Handle,
    capabilities: Vec<i32>,
}

/// Bounds one filesystem mount, so a guest that stops answering cannot hold the machine.
const MOUNT_TIMEOUT: Duration = Duration::from_secs(60);

impl GuestSession {
    pub(crate) fn supports(&self, capability: Capability) -> bool {
        self.capabilities.contains(&(capability as i32))
    }

    /// Have the agent mount the virtio-fs filesystem `tag` at `path`, which it resolves beneath
    /// the image's file root when `workspace`, else the guest's own root. With `replace_stale`
    /// a virtio-fs mount already there is detached first. Failures carry the agent's reason.
    pub(crate) fn mount_filesystem(
        &self,
        workspace: bool,
        path: &str,
        tag: &str,
        read_only: bool,
        replace_stale: bool,
    ) -> io::Result<()> {
        if !self.supports(Capability::FilesystemMount) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the guest agent cannot mount filesystems; rebuild the boot assets with a current agent",
            ));
        }
        let request = MountFilesystemRequest {
            root: if workspace {
                ProcessRoot::Workspace
            } else {
                ProcessRoot::Guest
            } as i32,
            path: path.to_owned(),
            tag: tag.to_owned(),
            read_only,
            replace_stale,
        };
        let channel = self.channel.clone();
        let reply = self.runtime.block_on(async move {
            tokio::time::timeout(MOUNT_TIMEOUT, async move {
                ControlClient::new(channel).mount_filesystem(request).await
            })
            .await
        });
        match reply {
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the guest did not finish the mount in time",
            )),
            Ok(Ok(_)) => Ok(()),
            Ok(Err(status)) => {
                let kind = match status.code() {
                    tonic::Code::InvalidArgument => io::ErrorKind::InvalidInput,
                    tonic::Code::NotFound => io::ErrorKind::NotFound,
                    tonic::Code::PermissionDenied => io::ErrorKind::PermissionDenied,
                    tonic::Code::Unimplemented | tonic::Code::FailedPrecondition => {
                        io::ErrorKind::Unsupported
                    }
                    _ => io::ErrorKind::Other,
                };
                Err(io::Error::new(kind, status.message().to_owned()))
            }
        }
    }
}

/// Owns the runtime and transport on a dedicated thread, independent of callers.
#[derive(Debug)]
pub(crate) struct GuestControl {
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    ready: mpsc::Receiver<io::Result<Arc<GuestSession>>>,
    done: mpsc::Receiver<()>,
    finished: bool,
    pub(crate) connection: Option<Arc<GuestSession>>,
    pub(crate) processes: Arc<std::sync::atomic::AtomicUsize>,
}

impl GuestControl {
    pub(crate) fn spawn(
        stream: LocalStream,
        platform: Platform,
        initialize_dns: Option<Ipv4Addr>,
    ) -> io::Result<Self> {
        let (cancel, mut cancelled) = tokio::sync::oneshot::channel();
        let (ready_tx, ready) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("nestlet-control".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => runtime.block_on(async move {
                        let result = tokio::select! {
                            result = async {
                                let session = connect(stream, platform).await?;
                                if let Some(resolver) = initialize_dns {
                                    initialize_workspace_dns(&session, resolver).await?;
                                }
                                Ok(session)
                            } => result,
                            _ = &mut cancelled => return,
                        };
                        match result {
                            Ok(session) => {
                                if ready_tx.send(Ok(Arc::new(session))).is_ok() {
                                    let _ = cancelled.await;
                                }
                            }
                            Err(error) => {
                                let _ = ready_tx.send(Err(error));
                            }
                        }
                    }),
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
                let _ = done_tx.send(());
            })?;
        Ok(Self {
            cancel: Some(cancel),
            ready,
            done,
            finished: false,
            connection: None,
            processes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    pub(crate) fn wait_ready(&mut self, timeout: Duration) -> io::Result<()> {
        let result = match self.ready.recv_timeout(timeout) {
            Ok(Ok(connection)) => {
                self.connection = Some(connection);
                Ok(())
            }
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "guest control transition timed out",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::other(
                "guest control worker exited during transition",
            )),
        };
        if result.is_err() {
            self.cancel.take();
        }
        result
    }

    pub(crate) fn stop(&mut self, timeout: Duration) -> io::Result<()> {
        self.cancel.take();
        match self.done.recv_timeout(timeout) {
            Ok(()) => {
                self.finished = true;
                Ok(())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "guest control worker shutdown timed out",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.finished = true;
                Err(io::Error::other(
                    "guest control worker failed during shutdown",
                ))
            }
        }
    }
}

async fn initialize_workspace_dns(session: &GuestSession, resolver: Ipv4Addr) -> io::Result<()> {
    if !session.supports(Capability::WorkspaceDns) {
        return Err(io::Error::other(
            "guest does not support workspace DNS initialization",
        ));
    }
    ControlClient::new(session.channel.clone())
        .configure_network(ConfigureNetworkRequest {
            workspace_dns_ipv4: resolver.to_string(),
        })
        .await
        .map_err(io::Error::other)?;
    Ok(())
}

/// `stream` for tokio, whose Windows side only knows sockets as TCP ones.
pub(crate) fn into_tokio(stream: LocalStream) -> io::Result<TokioStream> {
    stream.set_nonblocking(true)?;
    // macOS's 8 KiB send buffer is smaller than one stdin frame and stalls the VZ console.
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        let size: libc::c_int = 64 * 1024;
        // SAFETY: the descriptor is open and the option value has the stated length.
        let result = unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&raw const size).cast(),
                size_of_val(&size) as libc::socklen_t,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(unix)]
    return TokioStream::from_std(stream);
    #[cfg(windows)]
    TokioStream::from_std(stream.into())
}

pub(crate) async fn connect(stream: LocalStream, expected: Platform) -> io::Result<GuestSession> {
    let mut stream = into_tokio(stream)?;
    stream.write_all(TRANSITION).await?;
    let stream = Arc::new(Mutex::new(Some(stream)));
    // Output nobody reads yet counts against this window of the one connection that every
    // RPC of the machine shares, so it must never run out: each stream's own window of 2 MiB
    // bounds what is held.
    let endpoint =
        Endpoint::from_static("http://[::]:50051").initial_connection_window_size(u32::MAX >> 1);
    let channel = endpoint
        .connect_with_connector(tower::service_fn(move |_| {
            let stream = stream.lock().expect("connector mutex poisoned").take();
            async move {
                stream
                    .map(TokioIo::new)
                    .ok_or_else(|| io::Error::other("guest control reconnection unsupported"))
            }
        }))
        .await
        .map_err(io::Error::other)?;
    let response = ControlClient::new(channel.clone())
        .negotiate(NegotiateRequest { version: VERSION })
        .await
        .map_err(|status| {
            if matches!(
                status.code(),
                tonic::Code::Unimplemented
                    | tonic::Code::NotFound
                    | tonic::Code::FailedPrecondition
            ) {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "guest does not support nestlet.control.v3; rebuild the control fixture",
                )
            } else {
                io::Error::other(status)
            }
        })?
        .into_inner();
    if response.version != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "guest control version mismatch: expected {VERSION}, got {}",
                response.version
            ),
        ));
    }
    let platform = response.platform.and_then(|platform| {
        match (Os::try_from(platform.os), Arch::try_from(platform.arch)) {
            (Ok(Os::Linux), Ok(Arch::Amd64)) => Some(Platform::LINUX_X86_64),
            (Ok(Os::Linux), Ok(Arch::Arm64)) => Some(Platform::LINUX_AARCH64),
            (Ok(Os::Macos), Ok(Arch::Arm64)) => Some(Platform::MACOS_AARCH64),
            _ => None,
        }
    });
    if platform != Some(expected) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "guest control platform mismatch: expected {expected}, got {}",
                platform.map_or_else(
                    || "missing or unknown platform".into(),
                    |platform| platform.to_string()
                )
            ),
        ));
    }
    Ok(GuestSession {
        channel,
        runtime: tokio::runtime::Handle::current(),
        capabilities: response.capabilities,
    })
}

#[cfg(test)]
#[path = "../tests/unit/control.rs"]
mod tests;
