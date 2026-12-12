use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

use tokio::net::UnixListener;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

mod host {
    tonic::include_proto!("nestlet.host.v1");
}

#[path = "host_grpc/real_qemu.rs"]
mod real_qemu;
#[path = "conformance/registry.rs"]
mod registry;

const WORKSPACE_ID: &str = "58abb619-2c9b-4c0c-bd30-9b39a8b53423";

struct InspectFixture;

#[tonic::async_trait]
impl host::workspaces_server::Workspaces for InspectFixture {
    type AttachStream = tokio_stream::wrappers::ReceiverStream<Result<host::AttachEvent, Status>>;

    async fn attach(
        &self,
        _: Request<tonic::Streaming<host::AttachInput>>,
    ) -> Result<Response<Self::AttachStream>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn list(
        &self,
        _: Request<host::ListRequest>,
    ) -> Result<Response<host::ListResponse>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn inspect(
        &self,
        request: Request<host::WorkspaceRef>,
    ) -> Result<Response<host::WorkspaceStatus>, Status> {
        let id = request.into_inner().workspace_id;
        if id != WORKSPACE_ID {
            return Err(Status::not_found("unknown workspace"));
        }
        Ok(Response::new(host::WorkspaceStatus {
            workspace_id: id,
            state: host::WorkspaceState::Running as i32,
            endpoint: Some(host::LoopbackEndpoint {
                host: "127.0.0.1".into(),
                port: 43210,
            }),
            ..Default::default()
        }))
    }

    async fn start(
        &self,
        _: Request<host::StartRequest>,
    ) -> Result<Response<host::WorkspaceStatus>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn start_macos(
        &self,
        _: Request<host::StartMacosRequest>,
    ) -> Result<Response<host::WorkspaceStatus>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn renew(
        &self,
        _: Request<host::WorkspaceRef>,
    ) -> Result<Response<host::RenewResponse>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn release(
        &self,
        _: Request<host::WorkspaceRef>,
    ) -> Result<Response<host::WorkspaceStatus>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }
}

#[tokio::test]
#[ignore = "requires Bun on PATH"]
async fn bun_inspects_over_unix_socket() {
    let private = tempfile::Builder::new()
        .prefix("nestlet-grpc-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let socket = private.path().join("host.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let server = tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(host::workspaces_server::WorkspacesServer::new(
                InspectFixture,
            ))
            .serve_with_incoming(UnixListenerStream::new(listener)),
    );
    let client = tokio::task::spawn_blocking(move || {
        Command::new("bun")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/host-grpc/inspect.ts"))
            .arg(socket)
            .arg(WORKSPACE_ID)
            .output()
    })
    .await;
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    let output = client.unwrap().expect("run Bun transport client");
    assert!(
        output.status.success(),
        "Bun gRPC client failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
