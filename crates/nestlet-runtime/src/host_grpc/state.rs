use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tonic::{Request, Response, Status};

use super::wire::{self, workspaces_server::Workspaces};

#[path = "attach.rs"]
mod attach;

#[cfg(test)]
#[path = "../../tests/unit/host_grpc_state.rs"]
mod tests;

pub(super) trait Cleanup: Send {
    fn stop(&mut self) -> std::io::Result<()>;
}

pub(super) struct Completion {
    pub(super) failure: Option<wire::FailureKind>,
    pub(super) exit: Option<wire::ExitStatus>,
    pub(super) cleanup: Option<Box<dyn Cleanup>>,
}

pub(super) trait Driver: Send + Sync + 'static {
    fn run_macos(
        &self,
        _bundle: &Path,
        _request: &wire::StartMacosRequest,
        _control: &Control,
    ) -> Completion {
        Completion {
            failure: Some(wire::FailureKind::WorkspaceStart),
            exit: None,
            cleanup: None,
        }
    }
    fn run(&self, layout: &Path, request: &wire::StartRequest, control: &Control) -> Completion;
    fn attach(
        &self,
        _layout: &Path,
        _control: &Control,
        _network: bool,
    ) -> Result<
        (
            std::sync::Arc<crate::control::GuestSession>,
            Box<dyn Cleanup>,
        ),
        Completion,
    > {
        Err(Completion {
            failure: Some(wire::FailureKind::WorkspaceStart),
            exit: None,
            cleanup: None,
        })
    }
}

#[derive(Clone)]
pub(super) struct Service {
    inner: Arc<Inner>,
}
struct Inner {
    records: Mutex<BTreeMap<String, Record>>,
    driver: Arc<dyn Driver>,
    images: BTreeMap<String, PathBuf>,
    macos_bundles: BTreeMap<String, PathBuf>,
    ttl: Duration,
    max_records: usize,
    max_active: usize,
    foreground_guest_statistics: bool,
    runtime: tokio::runtime::Handle,
}
#[derive(Clone)]
enum Reservation {
    Forwarded(wire::StartRequest),
    Macos(wire::StartMacosRequest),
    Attached { image_id: String },
}

impl Reservation {
    fn workspace_id(&self) -> &str {
        match self {
            Self::Forwarded(request) => &request.workspace_id,
            Self::Macos(request) => &request.workspace_id,
            Self::Attached { .. } => unreachable!("attached ids are not reserved here"),
        }
    }
    fn same_start(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Forwarded(a), Self::Forwarded(b)) => a == b,
            (Self::Macos(a), Self::Macos(b)) => a == b,
            _ => false,
        }
    }
    fn image_id(&self) -> &str {
        match self {
            Self::Forwarded(request) => &request.image_id,
            Self::Macos(request) => &request.bundle_id,
            Self::Attached { image_id } => image_id,
        }
    }
}

struct Record {
    request: Option<Reservation>,
    state: wire::WorkspaceState,
    deadline: Option<Instant>,
    endpoint: Option<u16>,
    exit: Option<wire::ExitStatus>,
    failure: Option<wire::FailureKind>,
    cleanup_failed: bool,
    worker: bool,
    cleaning: bool,
    cleanup: Option<Box<dyn Cleanup>>,
}

#[derive(Clone)]
pub(super) struct Control {
    inner: Arc<Inner>,
    id: String,
}
impl Control {
    pub(super) fn cancelled(&self) -> bool {
        let mut records = self.inner.records.lock().unwrap();
        let record = records.get_mut(&self.id).unwrap();
        expire_record(record, Instant::now());
        record.deadline.is_none()
    }
    /// Mark RUNNING without an endpoint.
    pub(super) fn running(&self) -> bool {
        let mut records = self.inner.records.lock().unwrap();
        let record = records.get_mut(&self.id).unwrap();
        expire_record(record, Instant::now());
        if record.deadline.is_none() {
            return false;
        }
        record.state = wire::WorkspaceState::Running;
        true
    }
    pub(super) fn publish(&self, port: u16) -> bool {
        let mut records = self.inner.records.lock().unwrap();
        let record = records.get_mut(&self.id).unwrap();
        expire_record(record, Instant::now());
        if record.deadline.is_none() || port == 0 {
            return false;
        }
        record.endpoint = Some(port);
        record.state = wire::WorkspaceState::Running;
        true
    }
}

impl Service {
    pub(super) fn new(
        driver: Arc<dyn Driver>,
        images: BTreeMap<String, PathBuf>,
        macos_bundles: BTreeMap<String, PathBuf>,
        ttl: Duration,
        max_records: usize,
        max_active: usize,
        foreground_guest_statistics: bool,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                records: Mutex::new(BTreeMap::new()),
                driver,
                images,
                macos_bundles,
                ttl,
                max_records,
                max_active,
                foreground_guest_statistics,
                runtime: tokio::runtime::Handle::current(),
            }),
        }
    }
    pub(super) fn expire(&self) {
        self.expire_at(Instant::now());
    }
    fn expire_at(&self, now: Instant) {
        let mut records = self.inner.records.lock().unwrap();
        for (id, record) in records.iter_mut() {
            expire_record(record, now);
            self.cleanup(id, record);
        }
    }
    // Called with the records lock held; a resource is moved into exactly one cleanup attempt.
    fn cleanup(&self, id: &str, record: &mut Record) {
        if record.deadline.is_some()
            || record.worker
            || record.cleaning
            || record.cleanup_failed
            || record.state == wire::WorkspaceState::Released
        {
            return;
        }
        let Some(mut resource) = record.cleanup.take() else {
            record.state = wire::WorkspaceState::Released;
            return;
        };
        record.cleaning = true;
        record.state = wire::WorkspaceState::Releasing;
        let service = self.clone();
        let id = id.to_owned();
        self.inner.runtime.spawn_blocking(move || {
            let result = resource.stop();
            let mut records = service.inner.records.lock().unwrap();
            let record = records.get_mut(&id).unwrap();
            record.cleaning = false;
            if result.is_err() {
                record.cleanup = Some(resource);
                record.cleanup_failed = true;
                record.state = wire::WorkspaceState::CleanupFailed;
            } else {
                record.cleanup_failed = false;
                record.state = wire::WorkspaceState::Released;
            }
        });
    }
}

fn expire_record(record: &mut Record, now: Instant) {
    if record.deadline.is_some_and(|deadline| now >= deadline) {
        record.deadline = None;
        record.endpoint = None;
        record
            .failure
            .get_or_insert(wire::FailureKind::LeaseExpired);
        record.state = wire::WorkspaceState::Releasing;
    }
}
fn failure(kind: wire::FailureKind) -> wire::Failure {
    let message = match kind {
        wire::FailureKind::Preparation => "workspace preparation failed",
        wire::FailureKind::WorkspaceStart => "workspace start failed",
        wire::FailureKind::WorkloadStart => "workload start failed",
        wire::FailureKind::WorkloadExit => "workload exited",
        wire::FailureKind::ObservationLost => "workload observation lost",
        wire::FailureKind::LeaseExpired => "workspace lease expired",
        wire::FailureKind::Cleanup => "workspace cleanup failed",
        wire::FailureKind::Unspecified => "workspace failed",
    };
    wire::Failure {
        kind: kind as i32,
        message: message.into(),
    }
}
impl Service {
    /// Record a new workspace and run its driver on a blocking worker, or answer an equivalent
    /// earlier start with its current status.
    #[allow(clippy::result_large_err)] // tonic::Status is the gRPC error type everywhere here
    fn reserve(
        &self,
        reservation: Reservation,
        path: PathBuf,
    ) -> Result<Response<wire::WorkspaceStatus>, Status> {
        let id = reservation.workspace_id().to_owned();
        let mut records = self.inner.records.lock().unwrap();
        let now = Instant::now();
        if let Some(record) = records.get_mut(&id) {
            expire_record(record, now);
            self.cleanup(&id, record);
            return match &record.request {
                None => Err(Status::failed_precondition("workspace id was released")),
                Some(previous) if previous.same_start(&reservation) => {
                    Ok(Response::new(snapshot(&id, record, now)))
                }
                Some(_) => Err(Status::already_exists("workspace id conflicts")),
            };
        }
        if records.len() >= self.inner.max_records
            || records
                .values()
                .filter(|r| r.request.is_some() && r.state != wire::WorkspaceState::Released)
                .count()
                >= self.inner.max_active
        {
            return Err(Status::resource_exhausted("workspace capacity exhausted"));
        }
        let record = Record {
            request: Some(reservation.clone()),
            state: wire::WorkspaceState::Starting,
            deadline: Some(now + self.inner.ttl),
            endpoint: None,
            exit: None,
            failure: None,
            cleanup_failed: false,
            worker: true,
            cleaning: false,
            cleanup: None,
        };
        let status = snapshot(&id, &record, now);
        records.insert(id.clone(), record);
        let service = self.clone();
        self.inner.runtime.spawn_blocking(move || {
            let control = Control {
                inner: service.inner.clone(),
                id: id.clone(),
            };
            let completion = match &reservation {
                Reservation::Forwarded(request) => {
                    service.inner.driver.run(&path, request, &control)
                }
                Reservation::Macos(request) => {
                    service.inner.driver.run_macos(&path, request, &control)
                }
                Reservation::Attached { .. } => unreachable!("attach does not use reserve"),
            };
            let mut records = service.inner.records.lock().unwrap();
            let record = records.get_mut(&id).unwrap();
            expire_record(record, Instant::now());
            record.worker = false;
            record.endpoint = None;
            record.deadline = None;
            if let Some(kind) = completion.failure {
                record.failure.get_or_insert(kind);
            }
            record.exit = completion.exit;
            record.cleanup = completion.cleanup;
            record.state = wire::WorkspaceState::Releasing;
            service.cleanup(&id, record);
        });
        Ok(Response::new(status))
    }
}

fn snapshot(id: &str, record: &Record, now: Instant) -> wire::WorkspaceStatus {
    wire::WorkspaceStatus {
        workspace_id: id.into(),
        state: record.state as i32,
        endpoint: record.endpoint.map(|port| wire::LoopbackEndpoint {
            host: "127.0.0.1".into(),
            port: port.into(),
        }),
        lease_remaining_ms: record.deadline.map(|d| {
            d.saturating_duration_since(now)
                .as_millis()
                .min(u32::MAX as u128) as u32
        }),
        exit: record.exit,
        primary_failure: record.failure.map(failure),
        cleanup_failure: record
            .cleanup_failed
            .then(|| failure(wire::FailureKind::Cleanup)),
    }
}
fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(b),
        })
}
fn valid_ref(id: &str) -> Result<(), &'static str> {
    if valid_id(id) {
        Ok(())
    } else {
        Err("invalid workspace id")
    }
}
fn validate_workload(
    id: &str,
    image: &str,
    argv: &[String],
    env: &std::collections::HashMap<String, String>,
) -> Result<(), &'static str> {
    valid_ref(id)?;
    if image.is_empty()
        || image.len() > 128
        || image.contains('\0')
        || argv.is_empty()
        || argv[0].is_empty()
        || argv.len() > 1024
        || argv.iter().any(|s| s.len() > 16384 || s.contains('\0'))
        || env.len() > 1024
        || env.iter().any(|(k, v)| {
            k.is_empty()
                || k.len() > 16384
                || v.len() > 16384
                || k.contains(['\0', '='])
                || v.contains('\0')
        })
    {
        return Err("invalid workspace request");
    }
    let size = id.len()
        + image.len()
        + argv.iter().map(String::len).sum::<usize>()
        + env.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
    if size > 65536 {
        return Err("workspace request too large");
    }
    Ok(())
}

#[tonic::async_trait]
impl Workspaces for Service {
    type AttachStream = tokio_stream::wrappers::ReceiverStream<Result<wire::AttachEvent, Status>>;

    async fn attach(
        &self,
        request: Request<tonic::Streaming<wire::AttachInput>>,
    ) -> Result<Response<Self::AttachStream>, Status> {
        self.attach_stream(request.into_inner())
            .await
            .map_err(|status| *status)
    }

    async fn list(
        &self,
        _: Request<wire::ListRequest>,
    ) -> Result<Response<wire::ListResponse>, Status> {
        let now = Instant::now();
        let mut records = self.inner.records.lock().unwrap();
        let mut workspaces = Vec::new();
        for (id, record) in records.iter_mut() {
            expire_record(record, now);
            self.cleanup(id, record);
            if record.state != wire::WorkspaceState::Released
                && let Some(request) = &record.request
            {
                workspaces.push(wire::WorkspaceSummary {
                    workspace_id: id.clone(),
                    image_id: request.image_id().to_owned(),
                    state: record.state as i32,
                });
            }
        }
        Ok(Response::new(wire::ListResponse { workspaces }))
    }

    async fn start(
        &self,
        request: Request<wire::StartRequest>,
    ) -> Result<Response<wire::WorkspaceStatus>, Status> {
        let request = request.into_inner();
        validate_workload(
            &request.workspace_id,
            &request.image_id,
            &request.argv,
            &request.env,
        )
        .map_err(Status::invalid_argument)?;
        if !(1..=65535).contains(&request.guest_tcp_port) {
            return Err(Status::invalid_argument("invalid workspace request"));
        }
        let layout = self
            .inner
            .images
            .get(&request.image_id)
            .ok_or_else(|| Status::invalid_argument("unknown image"))?
            .clone();
        self.reserve(Reservation::Forwarded(request), layout)
    }

    async fn start_macos(
        &self,
        request: Request<wire::StartMacosRequest>,
    ) -> Result<Response<wire::WorkspaceStatus>, Status> {
        let request = request.into_inner();
        validate_workload(
            &request.workspace_id,
            &request.bundle_id,
            &request.argv,
            &request.env,
        )
        .map_err(Status::invalid_argument)?;
        let bundle = self
            .inner
            .macos_bundles
            .get(&request.bundle_id)
            .ok_or_else(|| Status::invalid_argument("unknown bundle"))?
            .clone();
        self.reserve(Reservation::Macos(request), bundle)
    }

    async fn inspect(
        &self,
        request: Request<wire::WorkspaceRef>,
    ) -> Result<Response<wire::WorkspaceStatus>, Status> {
        let id = request.into_inner().workspace_id;
        valid_ref(&id).map_err(Status::invalid_argument)?;
        let mut records = self.inner.records.lock().unwrap();
        let now = Instant::now();
        let record = records
            .get_mut(&id)
            .ok_or_else(|| Status::not_found("unknown workspace"))?;
        expire_record(record, now);
        self.cleanup(&id, record);
        Ok(Response::new(snapshot(&id, record, now)))
    }
    async fn renew(
        &self,
        request: Request<wire::WorkspaceRef>,
    ) -> Result<Response<wire::RenewResponse>, Status> {
        let id = request.into_inner().workspace_id;
        valid_ref(&id).map_err(Status::invalid_argument)?;
        let mut records = self.inner.records.lock().unwrap();
        let now = Instant::now();
        let record = records
            .get_mut(&id)
            .ok_or_else(|| Status::not_found("unknown workspace"))?;
        expire_record(record, now);
        if record.deadline.is_none() {
            self.cleanup(&id, record);
            return Err(Status::failed_precondition("workspace lease is closed"));
        }
        record.deadline = Some(now + self.inner.ttl);
        Ok(Response::new(wire::RenewResponse {
            lease_remaining_ms: self.inner.ttl.as_millis().min(u32::MAX as u128) as u32,
        }))
    }
    async fn release(
        &self,
        request: Request<wire::WorkspaceRef>,
    ) -> Result<Response<wire::WorkspaceStatus>, Status> {
        let id = request.into_inner().workspace_id;
        valid_ref(&id).map_err(Status::invalid_argument)?;
        let mut records = self.inner.records.lock().unwrap();
        let now = Instant::now();
        if !records.contains_key(&id) {
            if records.len() >= self.inner.max_records {
                return Err(Status::resource_exhausted("workspace capacity exhausted"));
            }
            records.insert(
                id.clone(),
                Record {
                    request: None,
                    state: wire::WorkspaceState::Released,
                    deadline: None,
                    endpoint: None,
                    exit: None,
                    failure: None,
                    cleanup_failed: false,
                    worker: false,
                    cleaning: false,
                    cleanup: None,
                },
            );
        }
        let record = records.get_mut(&id).unwrap();
        expire_record(record, now);
        record.deadline = None;
        record.endpoint = None;
        if record.state != wire::WorkspaceState::Released {
            record.state = wire::WorkspaceState::Releasing;
        }
        record.cleanup_failed = false;
        self.cleanup(&id, record);
        Ok(Response::new(snapshot(&id, record, now)))
    }
}
