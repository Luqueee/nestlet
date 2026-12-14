use std::sync::Arc;

#[cfg(target_os = "linux")]
use crate::platform::linux::{self, workspace};
use crate::{platform::current, process};

use nestlet_protocol::{
    READY, TRANSITION, VERSION,
    v3::{
        NegotiateRequest, NegotiateResponse, StartRequest, StopRequest, StopResponse,
        control_server::{Control, ControlServer},
    },
};
use tonic::{Request, Response, Status};

#[derive(Default, Clone)]
struct ControlService {
    processes: Arc<process::Processes>,
}

fn validate_root(request: &StartRequest, workspace_only: bool) -> Result<(), &'static str> {
    use nestlet_protocol::v3::ProcessRoot;
    match ProcessRoot::try_from(request.root) {
        Ok(ProcessRoot::Workspace) => Ok(()),
        Ok(ProcessRoot::Guest) if !workspace_only => {
            if request.user.is_some() || !request.proxy_env.is_empty() {
                Err("guest root does not support user or proxy environment")
            } else {
                Ok(())
            }
        }
        _ => Err("valid process root required"),
    }
}

#[tonic::async_trait]
impl Control for ControlService {
    type StartStream = process::ProcessStream;
    type RunStream = process::ProcessStream;

    async fn negotiate(
        &self,
        request: Request<NegotiateRequest>,
    ) -> Result<Response<NegotiateResponse>, Status> {
        if request.into_inner().version != VERSION {
            return Err(Status::failed_precondition("unsupported control version"));
        }
        Ok(Response::new(NegotiateResponse {
            version: VERSION,
            platform: Some(current::platform()),
            capabilities: current::capabilities(),
        }))
    }

    async fn configure_network(
        &self,
        request: Request<nestlet_protocol::v3::ConfigureNetworkRequest>,
    ) -> Result<Response<nestlet_protocol::v3::ConfigureNetworkResponse>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "workspace DNS is not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            let resolver = workspace::dns_resolver(&request.into_inner())
                .map_err(|_| Status::invalid_argument("invalid IPv4 resolver"))?;
            tokio::task::spawn_blocking(move || workspace::initialize_dns(resolver))
                .await
                .map_err(|e| Status::internal(format!("DNS initialization task: {e}")))?
                .map_err(|e| Status::failed_precondition(format!("DNS initialization: {e}")))?;
            Ok(Response::new(
                nestlet_protocol::v3::ConfigureNetworkResponse {},
            ))
        }
    }

    async fn start(
        &self,
        request: Request<StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        let request = request.into_inner();
        validate_root(&request, false).map_err(Status::invalid_argument)?;
        let stream = if request.root == nestlet_protocol::v3::ProcessRoot::Guest as i32 {
            self.processes.start(request).await.map_err(|e| *e)?
        } else {
            #[cfg(target_os = "macos")]
            {
                return Err(Status::failed_precondition(
                    "workspace root is not supported by this guest",
                ));
            }
            #[cfg(target_os = "linux")]
            {
                let context = tokio::task::spawn_blocking(move || workspace::prepare(request))
                    .await
                    .map_err(|e| Status::internal(format!("workspace preparation task: {e}")))?
                    .map_err(|e| Status::invalid_argument(format!("workspace context: {e}")))?;
                self.processes
                    .start_workspace(context)
                    .await
                    .map_err(|e| *e)?
            }
        };
        Ok(Response::new(stream))
    }

    async fn run(
        &self,
        request: Request<tonic::Streaming<nestlet_protocol::v3::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "foreground execution is not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            use nestlet_protocol::v3::run_input::Input;
            let mut input = request.into_inner();
            let start = match input.message().await? {
                Some(nestlet_protocol::v3::RunInput {
                    input: Some(Input::Start(start)),
                }) => start,
                _ => return Err(Status::invalid_argument("first input must be start")),
            };
            let request = start
                .process
                .ok_or_else(|| Status::invalid_argument("process is required"))?;
            validate_root(&request, true).map_err(Status::invalid_argument)?;
            if request.ignore_output {
                return Err(Status::invalid_argument(
                    "foreground output cannot be ignored",
                ));
            }
            if start
                .terminal
                .as_ref()
                .is_some_and(|size| !linux::process::valid_size(size))
            {
                return Err(Status::invalid_argument("invalid terminal size"));
            }
            let context = tokio::task::spawn_blocking(move || workspace::prepare(request))
                .await
                .map_err(|_| Status::internal("workspace preparation task failed"))?
                .map_err(|_| Status::invalid_argument("invalid workspace context"))?;
            let stream = self
                .processes
                .run_workspace(
                    context,
                    start.stdin,
                    start.terminal,
                    start.guest_statistics,
                    input,
                )
                .await
                .map_err(|e| *e)?;
            Ok(Response::new(stream))
        }
    }

    async fn stop(&self, request: Request<StopRequest>) -> Result<Response<StopResponse>, Status> {
        Ok(Response::new(
            self.processes
                .stop(request.into_inner().id)
                .await
                .map_err(|e| *e)?,
        ))
    }
}

/// The control port shared by consecutive control sessions.
///
/// A machine restored from a memory image wakes up in the middle of a session whose other
/// end, in the host, no longer exists. The new host connection first sends garbage that
/// ends that session with a protocol error; the agent then drains the port and announces
/// readiness again, as at boot, keeping its processes.
#[cfg(target_os = "linux")]
mod resumable {
    use std::io;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use std::time::Duration;

    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
    use tokio::sync::oneshot;
    use tokio_stream::StreamExt;
    use tonic::transport::{Server, server::Connected};

    use super::{ControlServer, ControlService, READY, TRANSITION};
    use crate::platform::linux::Port;

    /// How long the port must stay silent before a new session may start.
    const QUIET: Duration = Duration::from_millis(300);

    #[derive(Clone)]
    struct Shared(Arc<Mutex<Port>>);

    impl AsyncRead for Shared {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Shared {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_write(cx, buf)
        }
        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_flush(cx)
        }
        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_shutdown(cx)
        }
    }

    /// One connection's view of the port. Dropping it ends the session.
    struct Session {
        port: Shared,
        _ended: oneshot::Sender<()>,
    }

    impl Connected for Session {
        type ConnectInfo = ();
        fn connect_info(&self) {}
    }

    impl AsyncRead for Session {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.port).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Session {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.port).poll_write(cx, buf)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.port).poll_flush(cx)
        }
        // A session ending must not close the port's write half: that stops the bridge thread
        // for good and the next session could not talk.
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.port).poll_flush(cx)
        }
    }

    pub(super) async fn run(
        port: Port,
        service: ControlService,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let port = Shared(Arc::new(Mutex::new(port)));
        loop {
            let mut handshake = port.clone();
            handshake.write_all(READY).await?;
            let mut transition = [0; TRANSITION.len()];
            handshake.read_exact(&mut transition).await?;
            if transition != TRANSITION {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid control transition",
                )
                .into());
            }
            let (ended, wait) = oneshot::channel::<()>();
            let session = Session {
                port: port.clone(),
                _ended: ended,
            };
            let incoming =
                tokio_stream::once(Ok::<_, io::Error>(session)).chain(tokio_stream::pending());
            Server::builder()
                .add_service(ControlServer::new(service.clone()))
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = wait.await;
                })
                .await?;
            // Discard what the host sent to end the session, until the port is quiet.
            let mut sink = [0u8; 4096];
            let mut reader = port.clone();
            while let Ok(Ok(count)) = tokio::time::timeout(QUIET, reader.read(&mut sink)).await {
                if count == 0 {
                    break;
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    resumable::run(current::open_port().await?, ControlService::default()).await
}

#[cfg(not(target_os = "linux"))]
pub(crate) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::io;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_stream::StreamExt;
    use tonic::transport::Server;
    let mut port = current::open_port().await?;
    port.write_all(READY).await?;
    let mut transition = [0; TRANSITION.len()];
    port.read_exact(&mut transition).await?;
    if transition != TRANSITION {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "invalid control transition").into(),
        );
    }
    let incoming = tokio_stream::once(Ok::<_, io::Error>(port)).chain(tokio_stream::pending());
    Server::builder()
        .add_service(ControlServer::new(ControlService::default()))
        .serve_with_incoming(incoming)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestlet_protocol::v3::{Env, ProcessRoot};

    #[test]
    fn roots_are_explicit_and_guest_options_are_rejected() {
        let mut request = StartRequest::default();
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "valid process root required"
        );
        request.root = 99;
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "valid process root required"
        );
        request.root = ProcessRoot::Guest as i32;
        assert!(validate_root(&request, false).is_ok());
        assert_eq!(
            validate_root(&request, true).unwrap_err(),
            "valid process root required"
        );
        request.user = Some(String::new());
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "guest root does not support user or proxy environment"
        );
        request.user = None;
        request.proxy_env.push(Env {
            key: "HTTP_PROXY".into(),
            value: "x".into(),
        });
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "guest root does not support user or proxy environment"
        );
        request.root = ProcessRoot::Workspace as i32;
        assert!(validate_root(&request, true).is_ok());
    }

    #[tokio::test]
    async fn negotiation_rejects_wrong_version() {
        let service = ControlService::default();
        assert_eq!(
            service
                .negotiate(Request::new(NegotiateRequest {
                    version: VERSION - 1
                }))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::FailedPrecondition,
        );
        let response = service
            .negotiate(Request::new(NegotiateRequest { version: VERSION }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(response.version, VERSION);
        assert!(response.platform.is_some());
        #[cfg(target_os = "macos")]
        {
            let platform = response.platform.unwrap();
            assert_eq!(platform.os, nestlet_protocol::v3::Os::Macos as i32);
            assert_eq!(platform.arch, nestlet_protocol::v3::Arch::Arm64 as i32);
            // Guest-root execution needs no capability; nothing else is implemented.
            assert!(response.capabilities.is_empty());
        }
    }
}
