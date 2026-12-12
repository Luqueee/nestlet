use super::*;
use std::sync::{
    Condvar,
    atomic::{AtomicUsize, Ordering},
};

const ID: &str = "00000000-0000-4000-8000-000000000001";
const OTHER: &str = "00000000-0000-4000-8000-000000000002";

struct Gate {
    entered: AtomicUsize,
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
    fn run(&self, _: &Path, _: &wire::StartRequest, control: &Control) -> Completion {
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
    );
    (service, OpenOnDrop(driver))
}
fn start_request(id: &str) -> wire::StartRequest {
    wire::StartRequest {
        workspace_id: id.into(),
        image_id: "image".into(),
        argv: vec!["server".into()],
        env: Default::default(),
        guest_tcp_port: 80,
    }
}
fn reference(id: &str) -> Request<wire::WorkspaceRef> {
    Request::new(wire::WorkspaceRef {
        workspace_id: id.into(),
    })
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
async fn duplicate_capacity_and_release_fence() {
    let (service, gate) = setup(1, 1, false);
    let request = start_request(ID);
    service.start(Request::new(request.clone())).await.unwrap();
    service.start(Request::new(request.clone())).await.unwrap();
    let mut conflicting = request;
    conflicting.argv.push("different".into());
    assert_eq!(
        service
            .start(Request::new(conflicting))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::AlreadyExists
    );
    assert_eq!(
        service
            .start(Request::new(start_request(OTHER)))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::ResourceExhausted
    );
    until(|| gate.entered.load(Ordering::SeqCst) == 1).await;
    assert_eq!(
        service
            .release(reference(ID))
            .await
            .unwrap()
            .into_inner()
            .state,
        wire::WorkspaceState::Releasing as i32
    );
    assert_eq!(
        service.renew(reference(ID)).await.unwrap_err().code(),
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
            .start(Request::new(start_request(ID)))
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
        .start(Request::new(start_request(ID)))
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
        service.renew(reference(ID)).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
    service.expire_at(deadline);
    open(&gate);
    until(|| gate.stops.load(Ordering::SeqCst) == 1).await;
    assert_eq!(gate.published.load(Ordering::SeqCst), 0);
    assert_eq!(
        service
            .inspect(reference(ID))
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
        .start(Request::new(start_request(ID)))
        .await
        .unwrap();
    until(|| gate.entered.load(Ordering::SeqCst) == 1).await;
    let renewed = service.renew(reference(ID)).await.unwrap().into_inner();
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
        .start(Request::new(start_request(ID)))
        .await
        .unwrap();
    open(&gate);
    until(|| {
        service.inner.records.lock().unwrap().get(ID).unwrap().state
            == wire::WorkspaceState::CleanupFailed
    })
    .await;
    let status = service.inspect(reference(ID)).await.unwrap().into_inner();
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
            .start(Request::new(start_request(OTHER)))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::ResourceExhausted
    );
    service.release(reference(ID)).await.unwrap();
    until(|| {
        service.inner.records.lock().unwrap().get(ID).unwrap().state
            == wire::WorkspaceState::Released
    })
    .await;
    let status = service.inspect(reference(ID)).await.unwrap().into_inner();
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
            .release(reference(ID))
            .await
            .unwrap()
            .into_inner()
            .state,
        wire::WorkspaceState::Released as i32
    );
    assert_eq!(
        service
            .start(Request::new(start_request(ID)))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    assert_eq!(
        service.release(reference(OTHER)).await.unwrap_err().code(),
        tonic::Code::ResourceExhausted
    );
}
