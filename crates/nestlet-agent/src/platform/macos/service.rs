//! `nestlet.control.v3` for macOS guests: guest-root commands and the clock. Workspaces,
//! foreground commands and DNS are Linux features and are not advertised.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use nestlet_protocol::link;
use nestlet_protocol::v3::{
    Arch, Capability, ConfigureNetworkRequest, ConfigureNetworkResponse, NegotiateRequest,
    NegotiateResponse, Os, Platform, ProcessRoot, RunInput, SetClockRequest, SetClockResponse,
    StartRequest, StopRequest, StopResponse,
    control_server::{Control, ControlServer},
};
use nestlet_protocol::{READY, TRANSITION, VERSION};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::{Server, server::Connected};
use tonic::{Request, Response, Status};

use super::serial;
use crate::process::{ProcessStream, Processes};

#[derive(Default)]
struct ControlService {
    processes: Arc<Processes>,
}

fn platform() -> Platform {
    #[cfg(target_arch = "x86_64")]
    let arch = Arch::Amd64;
    #[cfg(not(target_arch = "x86_64"))]
    let arch = Arch::Arm64;
    Platform {
        os: Os::Macos as i32,
        arch: arch as i32,
    }
}

fn validate_start(request: &StartRequest) -> Result<(), &'static str> {
    if request.root != ProcessRoot::Guest as i32 {
        return Err("macOS guests only run guest-root commands");
    }
    if request.user.is_some() || !request.proxy_env.is_empty() {
        return Err("guest root does not support user or proxy environment");
    }
    Ok(())
}

fn set_system_clock(seconds: i64, nanos: u32) -> io::Result<()> {
    let time = libc::timeval {
        tv_sec: seconds as libc::time_t,
        tv_usec: (nanos / 1000) as libc::suseconds_t,
    };
    // SAFETY: `time` is a valid timeval and a null timezone is allowed.
    if unsafe { libc::settimeofday(&time, std::ptr::null()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[tonic::async_trait]
impl Control for ControlService {
    type StartStream = ProcessStream;
    type RunStream = ProcessStream;

    async fn negotiate(
        &self,
        request: Request<NegotiateRequest>,
    ) -> Result<Response<NegotiateResponse>, Status> {
        if request.into_inner().version != VERSION {
            return Err(Status::failed_precondition("unsupported control version"));
        }
        Ok(Response::new(NegotiateResponse {
            version: VERSION,
            platform: Some(platform()),
            capabilities: vec![Capability::SetClock as i32],
        }))
    }

    async fn configure_network(
        &self,
        _: Request<ConfigureNetworkRequest>,
    ) -> Result<Response<ConfigureNetworkResponse>, Status> {
        Err(Status::unimplemented("this guest has no workspace DNS"))
    }

    async fn start(
        &self,
        request: Request<StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        let request = request.into_inner();
        validate_start(&request).map_err(Status::invalid_argument)?;
        Ok(Response::new(
            self.processes.start(request).await.map_err(|e| *e)?,
        ))
    }

    async fn run(
        &self,
        _: Request<tonic::Streaming<RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        Err(Status::unimplemented(
            "this guest has no foreground workspace commands",
        ))
    }

    async fn stop(&self, request: Request<StopRequest>) -> Result<Response<StopResponse>, Status> {
        Ok(Response::new(
            self.processes
                .stop(request.into_inner().id)
                .await
                .map_err(|e| *e)?,
        ))
    }

    async fn set_clock(
        &self,
        request: Request<SetClockRequest>,
    ) -> Result<Response<SetClockResponse>, Status> {
        let SetClockRequest {
            unix_seconds,
            nanos,
        } = request.into_inner();
        if nanos >= 1_000_000_000 || unix_seconds < 0 {
            return Err(Status::invalid_argument("invalid time"));
        }
        tokio::task::spawn_blocking(move || set_system_clock(unix_seconds, nanos))
            .await
            .map_err(|error| Status::internal(format!("clock task: {error}")))?
            .map_err(|error| match error.kind() {
                io::ErrorKind::PermissionDenied => {
                    Status::failed_precondition("setting the clock needs the agent to run as root")
                }
                _ => Status::internal(format!("settimeofday: {error}")),
            })?;
        Ok(Response::new(SetClockResponse {}))
    }
}

struct Connection(DuplexStream);

impl Connected for Connection {
    type ConnectInfo = ();
    fn connect_info(&self) {}
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Connection {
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

/// Same transport framing as every other guest: the agent says READY, the host answers
/// TRANSITION, and gRPC follows.
async fn handshake(mut stream: DuplexStream) -> io::Result<Connection> {
    stream.write_all(READY).await?;
    let mut transition = [0; TRANSITION.len()];
    stream.read_exact(&mut transition).await?;
    if transition != TRANSITION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid control transition",
        ));
    }
    Ok(Connection(stream))
}

/// Serve control over the serial port. Every link session (the host restarts it after a memory
/// restore) gets a fresh gRPC connection; the previous one ends when its stream does.
pub(crate) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let device = serial::open().await?;
    let mut sessions = link::listen(device, link::Config::default());
    let (connections, incoming) = tokio::sync::mpsc::channel(1);
    tokio::spawn(async move {
        while let Some(stream) = sessions.next().await {
            let connections = connections.clone();
            tokio::spawn(async move {
                if let Ok(connection) = handshake(stream).await {
                    let _ = connections.send(Ok::<_, io::Error>(connection)).await;
                }
            });
        }
    });
    Server::builder()
        .add_service(ControlServer::new(ControlService::default()))
        .serve_with_incoming(ReceiverStream::new(incoming))
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/unit/macos_service.rs"]
mod tests;
