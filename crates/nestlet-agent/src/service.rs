use std::io;
use std::sync::Arc;

use crate::{
    platform::linux::{self, workspace},
    process,
};

use nestlet_protocol::{
    READY, TRANSITION, VERSION,
    v3::{
        NegotiateRequest, NegotiateResponse, StartRequest, StopRequest, StopResponse,
        control_server::{Control, ControlServer},
    },
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_stream::StreamExt;
use tonic::{Request, Response, Status, transport::Server};

#[derive(Default)]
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
        use nestlet_protocol::v3::Capability;
        if request.into_inner().version != VERSION {
            return Err(Status::failed_precondition("unsupported control version"));
        }
        Ok(Response::new(NegotiateResponse {
            version: VERSION,
            platform: Some(linux::platform()),
            capabilities: vec![
                Capability::WorkspaceRoot as i32,
                Capability::WorkspaceProxyEnv as i32,
                Capability::Foreground as i32,
                Capability::GuestStatistics as i32,
                Capability::WorkspaceDns as i32,
            ],
        }))
    }

    async fn configure_network(
        &self,
        request: Request<nestlet_protocol::v3::ConfigureNetworkRequest>,
    ) -> Result<Response<nestlet_protocol::v3::ConfigureNetworkResponse>, Status> {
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

    async fn start(
        &self,
        request: Request<StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        let request = request.into_inner();
        validate_root(&request, false).map_err(Status::invalid_argument)?;
        let stream = if request.root == nestlet_protocol::v3::ProcessRoot::Guest as i32 {
            self.processes.start(request).await.map_err(|e| *e)?
        } else {
            let context = tokio::task::spawn_blocking(move || workspace::prepare(request))
                .await
                .map_err(|e| Status::internal(format!("workspace preparation task: {e}")))?
                .map_err(|e| Status::invalid_argument(format!("workspace context: {e}")))?;
            self.processes
                .start_workspace(context)
                .await
                .map_err(|e| *e)?
        };
        Ok(Response::new(stream))
    }

    async fn run(
        &self,
        request: Request<tonic::Streaming<nestlet_protocol::v3::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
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

    async fn set_clock(
        &self,
        _: Request<nestlet_protocol::v3::SetClockRequest>,
    ) -> Result<Response<nestlet_protocol::v3::SetClockResponse>, Status> {
        Err(Status::unimplemented("this guest does not set its clock"))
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

pub(crate) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut port = linux::open_port().await?;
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
    }
}
