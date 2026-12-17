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
impl host::workspaces_service_server::WorkspacesService for InspectFixture {
    type AttachWorkspaceStream =
        tokio_stream::wrappers::ReceiverStream<Result<host::AttachWorkspaceResponse, Status>>;

    async fn attach_workspace(
        &self,
        _: Request<tonic::Streaming<host::AttachWorkspaceRequest>>,
    ) -> Result<Response<Self::AttachWorkspaceStream>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn list_workspaces(
        &self,
        _: Request<host::ListWorkspacesRequest>,
    ) -> Result<Response<host::ListWorkspacesResponse>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn get_workspace(
        &self,
        request: Request<host::GetWorkspaceRequest>,
    ) -> Result<Response<host::Workspace>, Status> {
        let id = request.into_inner().workspace_id;
        if id != WORKSPACE_ID {
            return Err(Status::not_found("unknown workspace"));
        }
        Ok(Response::new(host::Workspace {
            workspace_id: id,
            state: host::WorkspaceState::Running as i32,
            endpoint: Some(host::LoopbackEndpoint {
                host: "127.0.0.1".into(),
                port: 43210,
            }),
            ..Default::default()
        }))
    }

    async fn create_workspace(
        &self,
        _: Request<host::CreateWorkspaceRequest>,
    ) -> Result<Response<host::Workspace>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn renew_workspace(
        &self,
        _: Request<host::RenewWorkspaceRequest>,
    ) -> Result<Response<host::RenewWorkspaceResponse>, Status> {
        Err(Status::unimplemented(
            "transport fixture only supports Inspect",
        ))
    }

    async fn release_workspace(
        &self,
        _: Request<host::ReleaseWorkspaceRequest>,
    ) -> Result<Response<host::Workspace>, Status> {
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
            .add_service(
                host::workspaces_service_server::WorkspacesServiceServer::new(InspectFixture),
            )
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

/// The artifact check: a host built without `fault-injection` refuses a configuration holding
/// `system.faults` and exits before it binds its socket.
#[cfg(not(feature = "fault-injection"))]
#[test]
fn a_default_host_refuses_faults_without_serving() {
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let socket = dir.path().join("host.sock");
    let config = dir.path().join("host.json");
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "socket": socket,
            "images": { "fixture": dir.path() },
            "backend": { "kind": "qemu" },
            "assets": {
                "kernel": "/kernel", "initramfs": "/initramfs", "boot_image": "/boot",
                "blank_disk": "/blank", "cache_dir": "/cache"
            },
            "system": {
                "store": "/store",
                "firmware": { "code": "/code", "vars_template": "/vars" },
                "faults": { "qemu_terminate": { "mode": "ignore" } }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nestlet-host"))
        .arg(&config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fault injection is not compiled into this host"),
        "{stderr}"
    );
    assert!(!socket.exists());
}
