use super::*;
use std::sync::{
    Condvar,
    atomic::{AtomicUsize, Ordering},
};

const ID: &str = "00000000-0000-4000-8000-000000000001";
const OTHER: &str = "00000000-0000-4000-8000-000000000002";

struct Gate {
    entered: AtomicUsize,
    network_starts: AtomicUsize,
    proceed: Mutex<bool>,
    signal: Condvar,
    published: AtomicUsize,
    stops: Arc<AtomicUsize>,
    fail_first: bool,
}
struct Resource {
    stops: Arc<AtomicUsize>,
    fail_first: bool,
}
impl Cleanup for Resource {
    fn stop(&mut self) -> std::io::Result<()> {
        let count = self.stops.fetch_add(1, Ordering::SeqCst);
        if self.fail_first && count == 0 {
            Err(std::io::Error::other("secret"))
        } else {
            Ok(())
        }
    }
}
impl Driver for Gate {
    fn attach(
        &self,
        _: &Path,
        _: &Control,
        network: bool,
    ) -> Result<
        (
            std::sync::Arc<crate::control::GuestSession>,
            Box<dyn Cleanup>,
        ),
        Completion,
    > {
        if network {
            self.network_starts.fetch_add(1, Ordering::SeqCst);
        }
        self.entered.fetch_add(1, Ordering::SeqCst);
        let mut proceed = self.proceed.lock().unwrap();
        while !*proceed {
            proceed = self.signal.wait(proceed).unwrap();
        }
        Err(Completion {
            failure: Some(wire::FailureKind::WorkspaceStart),
            exit: None,
            cleanup: Some(Box::new(Resource {
                stops: self.stops.clone(),
                fail_first: self.fail_first,
            })),
        })
    }

    fn run(&self, _: &Path, _: &wire::CreateWorkspaceRequest, control: &Control) -> Completion {
        self.entered.fetch_add(1, Ordering::SeqCst);
        let mut proceed = self.proceed.lock().unwrap();
        while !*proceed {
            proceed = self.signal.wait(proceed).unwrap();
        }
        if control.publish(1234) {
            self.published.fetch_add(1, Ordering::SeqCst);
        }
        Completion {
            failure: Some(wire::FailureKind::WorkloadExit),
            exit: Some(wire::ExitStatus {
                outcome: Some(wire::exit_status::Outcome::Code(42)),
            }),
            cleanup: Some(Box::new(Resource {
                stops: self.stops.clone(),
                fail_first: self.fail_first,
            })),
        }
    }
}
struct OpenOnDrop(Arc<Gate>);
impl std::ops::Deref for OpenOnDrop {
    type Target = Gate;

    fn deref(&self) -> &Gate {
        &self.0
    }
}
impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        open(self);
    }
}
fn setup(max_records: usize, max_active: usize, fail_first: bool) -> (Service, OpenOnDrop) {
    let driver = Arc::new(Gate {
        entered: AtomicUsize::new(0),
        network_starts: AtomicUsize::new(0),
        proceed: Mutex::new(false),
        signal: Condvar::new(),
        published: AtomicUsize::new(0),
        stops: Arc::new(AtomicUsize::new(0)),
        fail_first,
    });
    let service = Service::new(
        driver.clone(),
        BTreeMap::from([("image".into(), PathBuf::from("/image"))]),
        Duration::from_secs(60),
        max_records,
        max_active,
        false,
    );
    (service, OpenOnDrop(driver))
}
fn start_request(id: &str) -> wire::CreateWorkspaceRequest {
    wire::CreateWorkspaceRequest {
        workspace_id: id.into(),
        image_id: "image".into(),
        argv: vec!["server".into()],
        env: Default::default(),
        guest_tcp_port: 80,
    }
}
/// The requests that select a workspace by id.
trait ById {
    fn by(id: &str) -> Self;
}
macro_rules! by_id {
    ($($request:ty),*) => {$(
        impl ById for $request {
            fn by(id: &str) -> Self {
                Self { workspace_id: id.into() }
            }
        }
    )*};
}
by_id!(
    wire::GetWorkspaceRequest,
    wire::RenewWorkspaceRequest,
    wire::ReleaseWorkspaceRequest
);
fn reference<T: ById>(id: &str) -> Request<T> {
    Request::new(T::by(id))
}
fn open(gate: &Gate) {
    *gate.proceed.lock().unwrap() = true;
    gate.signal.notify_all();
}
async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("worker did not settle");
}

#[tokio::test]
async fn attach_disconnect_releases_and_fences_old_start() {
    exercise_attachment(false).await;
}

#[tokio::test]
async fn opted_in_network_startup_failure_releases_workspace() {
    exercise_attachment(true).await;
}

async fn exercise_attachment(network: bool) {
    let (service, gate) = setup(4, 3, false);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(
                wire::workspaces_service_server::WorkspacesServiceServer::new(service.clone()),
            )
            .serve_with_incoming(tokio_stream::wrappers::UnixListenerStream::new(listener)),
    );
    let channel = tonic::transport::Endpoint::from_static("http://[::]:50051")
        .connect_with_connector(tower::service_fn(move |_| {
            let socket = socket.clone();
            async move {
                tokio::net::UnixStream::connect(socket)
                    .await
                    .map(hyper_util::rt::TokioIo::new)
            }
        }))
        .await
        .unwrap();
    let mut client = tonic::client::Grpc::new(channel);
    client.ready().await.unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tx.send(wire::AttachWorkspaceRequest {
        input: Some(wire::attach_workspace_request::Input::Start(
            wire::AttachStart {
                workspace_id: ID.into(),
                image_id: "image".into(),
                argv: vec!["shell".into()],
                env: Default::default(),
                stdin: true,
                terminal: None,
                network,
            },
        )),
    })
    .await
    .unwrap();
    let response: Response<tonic::Streaming<wire::AttachWorkspaceResponse>> = client
        .streaming(
            Request::new(tokio_stream::wrappers::ReceiverStream::new(rx)),
            tonic::codegen::http::uri::PathAndQuery::from_static(
                "/nestlet.host.v1.WorkspacesService/AttachWorkspace",
            ),
            tonic::codec::ProstCodec::default(),
        )
        .await
        .unwrap();
    until(|| gate.entered.load(Ordering::SeqCst) == 1).await;
    assert_eq!(
        gate.network_starts.load(Ordering::SeqCst),
        usize::from(network)
    );
    client.ready().await.unwrap();
    let (duplicate_tx, duplicate_rx) = tokio::sync::mpsc::channel(1);
    duplicate_tx
        .send(wire::AttachWorkspaceRequest {
            input: Some(wire::attach_workspace_request::Input::Start(
                wire::AttachStart {
                    workspace_id: ID.into(),
                    image_id: "image".into(),
                    argv: vec!["shell".into()],
                    env: Default::default(),
                    stdin: true,
                    terminal: None,
                    network: !network,
                },
            )),
        })
        .await
        .unwrap();
    let duplicate: Result<Response<tonic::Streaming<wire::AttachWorkspaceResponse>>, Status> =
        client
            .streaming(
                Request::new(tokio_stream::wrappers::ReceiverStream::new(duplicate_rx)),
                tonic::codegen::http::uri::PathAndQuery::from_static(
                    "/nestlet.host.v1.WorkspacesService/AttachWorkspace",
                ),
                tonic::codec::ProstCodec::default(),
            )
            .await;
    assert_eq!(duplicate.unwrap_err().code(), tonic::Code::AlreadyExists);
    assert_eq!(
        service
            .create_workspace(Request::new(start_request(ID)))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::AlreadyExists
    );
    let list = service
        .list_workspaces(Request::new(wire::ListWorkspacesRequest::default()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(list.workspaces[0].workspace_id, ID);
    if network {
        open(&gate);
        let error = tokio::time::timeout(Duration::from_secs(5), response.into_inner().message())
            .await
            .expect("network startup failure was not delivered")
            .unwrap_err();
        assert_eq!(error.code(), tonic::Code::Unavailable);
        assert!(
            error
                .message()
                .contains("network-enabled workspace startup")
        );
        drop(tx);
    } else {
        drop(response);
        drop(tx);
        open(&gate);
    }
    until(|| gate.stops.load(Ordering::SeqCst) == 1).await;
    until(|| service.inner.records.lock().unwrap()[ID].state == wire::WorkspaceState::Released)
        .await;
    assert_eq!(
        service
            .renew_workspace(reference(ID))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    server.abort();
}

#[tokio::test]
async fn list_is_sorted_and_omits_released_tombstones() {
    let (service, gate) = setup(4, 3, false);
    service
        .create_workspace(Request::new(start_request(OTHER)))
        .await
        .unwrap();
    service
        .create_workspace(Request::new(start_request(ID)))
        .await
        .unwrap();
    let tombstone = "00000000-0000-4000-8000-000000000003";
    service
        .release_workspace(reference(tombstone))
        .await
        .unwrap();
    let list = service
        .list_workspaces(Request::new(wire::ListWorkspacesRequest::default()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        list.workspaces
            .iter()
            .map(|w| w.workspace_id.as_str())
            .collect::<Vec<_>>(),
        vec![ID, OTHER]
    );
    assert!(list.workspaces.iter().all(|w| w.image_id == "image"));
    open(&gate);
}

#[tokio::test]
async fn list_pages_by_id_and_a_released_workspace_between_pages_skips_nothing() {
    const THIRD: &str = "00000000-0000-4000-8000-000000000003";
    let (service, gate) = setup(4, 3, false);
    for id in [THIRD, OTHER, ID] {
        service
            .create_workspace(Request::new(start_request(id)))
            .await
            .unwrap();
    }
    let page = |token: String| {
        service.list_workspaces(Request::new(wire::ListWorkspacesRequest {
            page_size: 1,
            page_token: token,
        }))
    };
    let first = page(String::new()).await.unwrap().into_inner();
    assert_eq!(first.workspaces[0].workspace_id, ID);
    assert!(!first.next_page_token.is_empty());
    // The one the token names is released before the next page.
    service.release_workspace(reference(ID)).await.unwrap();
    let second = page(first.next_page_token).await.unwrap().into_inner();
    assert_eq!(second.workspaces[0].workspace_id, OTHER);
    let third = page(second.next_page_token).await.unwrap().into_inner();
    assert_eq!(third.workspaces[0].workspace_id, THIRD);
    assert_eq!(third.next_page_token, "");
    let error = page("v1.images.00".into()).await.unwrap_err();
    assert_eq!(error.code(), tonic::Code::InvalidArgument);
    open(&gate);
}

#[tokio::test]
async fn duplicate_capacity_and_release_fence() {
    let (service, gate) = setup(1, 1, false);
    let request = start_request(ID);
    service
        .create_workspace(Request::new(request.clone()))
        .await
        .unwrap();
    service
        .create_workspace(Request::new(request.clone()))
        .await
        .unwrap();
    let mut conflicting = request;
    conflicting.argv.push("different".into());
    assert_eq!(
        service
            .create_workspace(Request::new(conflicting))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::AlreadyExists
    );
    assert_eq!(
        service
            .create_workspace(Request::new(start_request(OTHER)))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::ResourceExhausted
    );
    until(|| gate.entered.load(Ordering::SeqCst) == 1).await;
    assert_eq!(
        service
            .release_workspace(reference(ID))
            .await
            .unwrap()
            .into_inner()
            .state,
        wire::WorkspaceState::Releasing as i32
    );
    assert_eq!(
        service
            .renew_workspace(reference(ID))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    open(&gate);
    until(|| gate.stops.load(Ordering::SeqCst) == 1).await;
    until(|| {
        service.inner.records.lock().unwrap().get(ID).unwrap().state
            == wire::WorkspaceState::Released
    })
    .await;
    assert_eq!(gate.published.load(Ordering::SeqCst), 0);
    assert_eq!(gate.entered.load(Ordering::SeqCst), 1);
    assert_eq!(
        service
            .create_workspace(Request::new(start_request(ID)))
            .await
            .unwrap()
            .into_inner()
            .state,
        wire::WorkspaceState::Released as i32
    );
}

#[tokio::test]
async fn expiry_is_checked_before_renew_and_publish() {
    let (service, gate) = setup(2, 1, false);
    service
        .create_workspace(Request::new(start_request(ID)))
        .await
        .unwrap();
    until(|| gate.entered.load(Ordering::SeqCst) == 1).await;
    let deadline = Instant::now();
    service
        .inner
        .records
        .lock()
        .unwrap()
        .get_mut(ID)
        .unwrap()
        .deadline = Some(deadline);
    assert_eq!(
        service
            .renew_workspace(reference(ID))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    service.expire_at(deadline);
    open(&gate);
    until(|| gate.stops.load(Ordering::SeqCst) == 1).await;
    assert_eq!(gate.published.load(Ordering::SeqCst), 0);
    assert_eq!(
        service
            .get_workspace(reference(ID))
            .await
            .unwrap()
            .into_inner()
            .primary_failure
            .unwrap()
            .kind,
        wire::FailureKind::LeaseExpired as i32
    );
}

#[tokio::test]
async fn timer_fences_an_in_flight_start_without_an_rpc() {
    let (service, gate) = setup(2, 1, false);
    service
        .create_workspace(Request::new(start_request(ID)))
        .await
        .unwrap();
    until(|| gate.entered.load(Ordering::SeqCst) == 1).await;
    let renewed = service
        .renew_workspace(reference(ID))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(renewed.lease_remaining_ms, 60_000);
    let expired = service.inner.records.lock().unwrap()[ID].deadline.unwrap();
    service.expire_at(expired);
    assert_eq!(
        service.inner.records.lock().unwrap()[ID].state,
        wire::WorkspaceState::Releasing
    );
    open(&gate);
    until(|| gate.stops.load(Ordering::SeqCst) == 1).await;
    assert_eq!(gate.published.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cleanup_retry_preserves_primary_and_exit() {
    let (service, gate) = setup(2, 1, true);
    service
        .create_workspace(Request::new(start_request(ID)))
        .await
        .unwrap();
    open(&gate);
    until(|| {
        service.inner.records.lock().unwrap().get(ID).unwrap().state
            == wire::WorkspaceState::CleanupFailed
    })
    .await;
    let active = service
        .list_workspaces(Request::new(wire::ListWorkspacesRequest::default()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(active.workspaces.len(), 1);
    assert_eq!(active.workspaces[0].workspace_id, ID);
    assert_eq!(
        active.workspaces[0].state,
        wire::WorkspaceState::CleanupFailed as i32
    );
    let status = service
        .get_workspace(reference(ID))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        status.primary_failure.unwrap().kind,
        wire::FailureKind::WorkloadExit as i32
    );
    assert_eq!(
        status.cleanup_failure.unwrap().kind,
        wire::FailureKind::Cleanup as i32
    );
    assert_eq!(
        status.exit.unwrap().outcome,
        Some(wire::exit_status::Outcome::Code(42))
    );
    assert_eq!(
        service
            .create_workspace(Request::new(start_request(OTHER)))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::ResourceExhausted
    );
    service.release_workspace(reference(ID)).await.unwrap();
    until(|| {
        service.inner.records.lock().unwrap().get(ID).unwrap().state
            == wire::WorkspaceState::Released
    })
    .await;
    let status = service
        .get_workspace(reference(ID))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        status.primary_failure.unwrap().kind,
        wire::FailureKind::WorkloadExit as i32
    );
    assert!(status.cleanup_failure.is_none());
    assert_eq!(gate.stops.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn release_marker_blocks_late_start() {
    let (service, _) = setup(1, 1, false);
    assert_eq!(
        service
            .release_workspace(reference(ID))
            .await
            .unwrap()
            .into_inner()
            .state,
        wire::WorkspaceState::Released as i32
    );
    assert_eq!(
        service
            .create_workspace(Request::new(start_request(ID)))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    assert_eq!(
        service
            .release_workspace(reference(OTHER))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::ResourceExhausted
    );
}
