//! `nestlet.machines.v1.Machines`: machines booted from sealed system disks.
//!
//! Machines live for the host session. Every blocking QEMU or guest call runs on the blocking
//! pool, and a dropped host drops its workspaces, which stops them.
// tonic's `Status` is the error type of every handler here.
#![allow(clippy::result_large_err)]
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use tonic::{Request, Response, Status};

use crate::{
    Backend, BridgeAttachment, DiskLease, DiskManifest, ExitStatus, FrozenDisk, LogMode,
    MachineResources, NetworkConfig, OutputCallback, ProcessOutcome, ProcessRequest,
    SystemDiskStore, SystemWorkspaceConfig, Workspace,
};
use wire::{MachineState, machines_server::Machines};

pub(super) mod wire {
    tonic::include_proto!("nestlet.machines.v1");
}

/// Replay ids and destroyed machines remembered per host session.
const RETAINED: usize = 1024;
const DEFAULT_START: Duration = Duration::from_secs(120);
const MAX_START: Duration = Duration::from_secs(600);
const DEFAULT_EXEC: Duration = Duration::from_secs(60);
const MAX_EXEC: Duration = Duration::from_secs(600);
const DEFAULT_SEAL: Duration = Duration::from_secs(120);
const MAX_SEAL: Duration = Duration::from_secs(600);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_OUTPUT: usize = 64 * 1024;
/// Both streams fit in one gRPC message under the common 4 MiB client limit.
const MAX_OUTPUT: usize = 1024 * 1024;
/// What a fork's child runs, as guest root, before it first touches a network: a fresh
/// machine ID and SSH host keys that the guest regenerates on its next boot.
const RESET_IDENTITY: &str = "truncate -s 0 /etc/machine-id && rm -f /etc/ssh/ssh_host_* && sync";
const GUEST_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// A failed boot. `retained` holds the machine when its cleanup could not be confirmed.
pub(super) struct BootFailure {
    pub(super) message: String,
    pub(super) retained: Option<Box<dyn Instance>>,
}

/// The QEMU-facing part, replaceable in tests.
pub(super) trait Runtime: Send + Sync + 'static {
    /// Boot `disk` and return once the guest accepts control, within `timeout`.
    fn boot(
        &self,
        disk: &Path,
        resources: MachineResources,
        bridge: Option<BridgeAttachment>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure>;
    /// Whether instances can freeze their running disk (see [`Instance::capture`]).
    fn live_disk_capture(&self) -> bool;
    /// Boot a machine that continues from `view`, which the machine keeps alive.
    fn boot_view(
        &self,
        view: Arc<FrozenDisk>,
        resources: MachineResources,
        bridge: Option<BridgeAttachment>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure>;
}

pub(super) struct Execution {
    pub(super) status: ExitStatus,
    pub(super) stdout: Capture,
    pub(super) stderr: Capture,
}

/// One booted machine.
pub(super) trait Instance: Send {
    fn exec(
        &self,
        argv: Vec<String>,
        timeout: Duration,
        max_output: usize,
    ) -> io::Result<Execution>;
    /// Graceful power off; the machine keeps its resources until `stop`.
    fn shutdown(&mut self, timeout: Duration) -> io::Result<()>;
    fn seal(
        &mut self,
        store: &SystemDiskStore,
        id: &str,
        parent: &str,
        timeout: Duration,
    ) -> io::Result<DiskManifest>;
    /// Freeze the running disk as a view and keep running on a new layer. The caller quiesces
    /// the guest first.
    fn capture(&mut self, timeout: Duration) -> io::Result<Arc<FrozenDisk>>;
    /// After `shutdown`, keep the final disk as a view.
    fn freeze_stopped(&mut self) -> io::Result<Arc<FrozenDisk>>;
    /// Release everything; idempotent once it has succeeded.
    fn stop(&mut self) -> io::Result<()>;
    fn running(&mut self) -> bool;
}

/// Bytes of one output stream up to a cap; the rest is dropped and flagged.
pub(super) struct Capture {
    pub(super) bytes: Vec<u8>,
    pub(super) truncated: bool,
    cap: usize,
}

impl Capture {
    pub(super) fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::new(),
            truncated: false,
            cap,
        }
    }

    pub(super) fn push(&mut self, chunk: &[u8]) {
        let take = chunk.len().min(self.cap - self.bytes.len());
        self.bytes.extend_from_slice(&chunk[..take]);
        self.truncated |= take < chunk.len();
    }
}

pub(super) struct QemuRuntime {
    backend: Arc<dyn Backend>,
    disk_root: PathBuf,
}

impl QemuRuntime {
    pub(super) fn new(backend: Arc<dyn Backend>, disk_root: PathBuf) -> Self {
        Self { backend, disk_root }
    }
}

impl QemuRuntime {
    fn launch(
        &self,
        disk: &Path,
        pin: Option<Arc<FrozenDisk>>,
        resources: MachineResources,
        bridge: Option<BridgeAttachment>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let guest =
            |workspace| Box::new(Guest(workspace, self.disk_root.clone())) as Box<dyn Instance>;
        let failure = |message: String, retained: Option<Workspace>| BootFailure {
            message,
            retained: retained.map(guest),
        };
        let mut workspace = Workspace::start_system(SystemWorkspaceConfig {
            backend: self.backend.clone(),
            resources,
            system_disk: disk.to_owned(),
            disk_root: self.disk_root.clone(),
            run_root: Some(self.disk_root.join("run")),
            pin,
            network: bridge.map(|bridge| NetworkConfig {
                bridge: Some(bridge),
                ..NetworkConfig::default()
            }),
            startup_timeout: timeout,
            shutdown_timeout: SHUTDOWN_TIMEOUT,
        })
        .map_err(|error| failure(error.to_string(), error.pending.map(|pending| *pending)))?;
        if let Err(error) = workspace.enable_control(timeout) {
            return Err(match workspace.stop() {
                Ok(()) => failure(format!("guest control: {error}"), None),
                Err(cleanup) => failure(
                    format!("guest control: {error}; cleanup failed: {cleanup}"),
                    Some(workspace),
                ),
            });
        }
        Ok(guest(workspace))
    }
}

impl Runtime for QemuRuntime {
    fn boot(
        &self,
        disk: &Path,
        resources: MachineResources,
        bridge: Option<BridgeAttachment>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.launch(disk, None, resources, bridge, timeout)
    }

    fn live_disk_capture(&self) -> bool {
        self.backend.live_disk_capture()
    }

    fn boot_view(
        &self,
        view: Arc<FrozenDisk>,
        resources: MachineResources,
        bridge: Option<BridgeAttachment>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let path = view.path().to_owned();
        self.launch(&path, Some(view), resources, bridge, timeout)
    }
}

/// A booted workspace and the store root its frozen views live in.
struct Guest(Workspace, PathBuf);

impl Instance for Guest {
    fn exec(
        &self,
        argv: Vec<String>,
        timeout: Duration,
        max_output: usize,
    ) -> io::Result<Execution> {
        let stdout = Arc::new(Mutex::new(Capture::new(max_output)));
        let stderr = Arc::new(Mutex::new(Capture::new(max_output)));
        let sink = |capture: &Arc<Mutex<Capture>>| -> OutputCallback {
            let capture = capture.clone();
            Box::new(move |bytes| {
                capture.lock().unwrap().push(bytes);
                Ok(())
            })
        };
        let deadline = Instant::now() + timeout;
        let mut process = self.0.spawn(
            ProcessRequest {
                argv,
                cwd: "/".into(),
                env: vec![("PATH".into(), GUEST_PATH.into())],
                use_proxy: false,
            },
            LogMode::Callbacks {
                stdout: sink(&stdout),
                stderr: sink(&stderr),
            },
            timeout,
        )?;
        let outcome = process.wait_deadline(deadline.saturating_duration_since(Instant::now()));
        let status = match outcome {
            Some(ProcessOutcome::Exited(status)) => status,
            Some(ProcessOutcome::OutputFailure(message)) => {
                return Err(io::Error::other(format!("output incomplete: {message}")));
            }
            Some(ProcessOutcome::Uncertain(message)) => {
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, message));
            }
            None => {
                let _ = process.stop(Duration::from_secs(5));
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the command exceeded its timeout",
                ));
            }
        };
        let take = |capture: Arc<Mutex<Capture>>| {
            let mut capture = capture.lock().unwrap();
            Capture {
                bytes: std::mem::take(&mut capture.bytes),
                truncated: capture.truncated,
                cap: capture.cap,
            }
        };
        Ok(Execution {
            status,
            stdout: take(stdout),
            stderr: take(stderr),
        })
    }

    fn shutdown(&mut self, timeout: Duration) -> io::Result<()> {
        self.0.shutdown_graceful(timeout)
    }

    fn seal(
        &mut self,
        store: &SystemDiskStore,
        id: &str,
        parent: &str,
        timeout: Duration,
    ) -> io::Result<DiskManifest> {
        self.0.seal(store, id, parent, timeout)
    }

    fn capture(&mut self, timeout: Duration) -> io::Result<Arc<FrozenDisk>> {
        self.0.capture_disk(&self.1, timeout)
    }

    fn freeze_stopped(&mut self) -> io::Result<Arc<FrozenDisk>> {
        self.0.freeze_stopped_disk(&self.1)
    }

    fn stop(&mut self) -> io::Result<()> {
        self.0.stop()
    }

    fn running(&mut self) -> bool {
        self.0.is_running().unwrap_or(true)
    }
}

struct Info {
    state: MachineState,
    cleanup_failure: String,
}

/// What a machine owns. The instance drops before the lease that pins its disk.
struct Resources {
    instance: Option<Box<dyn Instance>>,
    _lease: Option<DiskLease>,
}

struct Slot {
    id: String,
    name: String,
    disk_id: String,
    mac: String,
    /// What the machine was started with; a fork inherits it.
    shape: MachineResources,
    /// The disk was captured for a fork, or the machine booted from a captured view: it can
    /// no longer be sealed.
    frozen: AtomicBool,
    info: Mutex<Info>,
    /// Held for the whole of any blocking operation on the machine.
    resources: Mutex<Resources>,
}

impl Slot {
    fn new(
        name: String,
        disk_id: String,
        bridge: Option<&BridgeAttachment>,
        shape: MachineResources,
        frozen: bool,
    ) -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            id: new_id()?,
            name,
            disk_id,
            mac: bridge.map(BridgeAttachment::mac_string).unwrap_or_default(),
            shape,
            frozen: AtomicBool::new(frozen),
            info: Mutex::new(Info {
                state: MachineState::Unspecified,
                cleanup_failure: String::new(),
            }),
            resources: Mutex::new(Resources {
                instance: None,
                _lease: None,
            }),
        }))
    }

    fn state(&self) -> MachineState {
        self.info.lock().unwrap().state
    }

    fn set(&self, state: MachineState, cleanup_failure: String) {
        *self.info.lock().unwrap() = Info {
            state,
            cleanup_failure,
        };
    }

    fn machine(&self) -> wire::Machine {
        let info = self.info.lock().unwrap();
        wire::Machine {
            machine_id: self.id.clone(),
            name: self.name.clone(),
            disk_id: self.disk_id.clone(),
            state: info.state as i32,
            mac: self.mac.clone(),
            cleanup_failure: info.cleanup_failure.clone(),
        }
    }

    fn require(&self, wanted: MachineState) -> Result<(), Status> {
        let state = self.state();
        (state == wanted).then_some(()).ok_or_else(|| {
            Status::failed_precondition(format!("machine is {}", state.as_str_name()))
        })
    }
}

#[derive(Default)]
struct Registry {
    machines: BTreeMap<String, Arc<Slot>>,
    /// request_id to a fingerprint of its input and the machine it created.
    replays: BTreeMap<String, (String, String)>,
    replay_order: VecDeque<String>,
    destroyed: VecDeque<String>,
}

struct Inner {
    runtime: Box<dyn Runtime>,
    store: SystemDiskStore,
    bridges: Vec<String>,
    max_machines: usize,
    registry: Mutex<Registry>,
}

/// A host without a `system` section answers every call with UNIMPLEMENTED.
#[derive(Clone)]
pub(super) struct Service {
    inner: Option<Arc<Inner>>,
}

impl Service {
    pub(super) fn unconfigured() -> Self {
        Self { inner: None }
    }

    pub(super) fn new(
        runtime: Box<dyn Runtime>,
        store: SystemDiskStore,
        bridges: Vec<String>,
        max_machines: usize,
    ) -> Self {
        Self {
            inner: Some(Arc::new(Inner {
                runtime,
                store,
                bridges,
                max_machines,
                registry: Mutex::default(),
            })),
        }
    }

    fn inner(&self) -> Result<Arc<Inner>, Status> {
        self.inner
            .clone()
            .ok_or_else(|| Status::unimplemented("this host has no system disk support"))
    }
}

fn status_of(error: io::Error) -> Status {
    use io::ErrorKind::*;
    let text = error.to_string();
    match error.kind() {
        NotFound => Status::not_found(text),
        InvalidInput => Status::invalid_argument(text),
        AlreadyExists => Status::already_exists(text),
        TimedOut => Status::deadline_exceeded(text),
        WouldBlock | InvalidData => Status::failed_precondition(text),
        ConnectionAborted | BrokenPipe => Status::unavailable(text),
        _ => Status::internal(text),
    }
}

fn new_id() -> io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// A bounded duration from a request field where zero selects `default`.
fn bounded(ms: u32, default: Duration, max: Duration, what: &str) -> Result<Duration, Status> {
    let value = if ms == 0 {
        default
    } else {
        Duration::from_millis(ms.into())
    };
    if value > max {
        return Err(Status::invalid_argument(format!(
            "{what} exceeds {} ms",
            max.as_millis()
        )));
    }
    Ok(value)
}

/// The digest of a base disk is its sha256; a child's covers its parent's digest and its own.
fn chain_digest(store: &SystemDiskStore, id: &str) -> io::Result<String> {
    let manifest = store.manifest(id)?;
    let Some(parent) = &manifest.parent else {
        return Ok(manifest.sha256);
    };
    let joined = chain_digest(store, parent)? + &manifest.sha256;
    Ok(Sha256::digest(joined.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn disk(store: &SystemDiskStore, id: &str) -> io::Result<wire::Disk> {
    Ok(wire::Disk {
        disk_id: id.to_owned(),
        parent_id: store.manifest(id)?.parent.unwrap_or_default(),
        digest: chain_digest(store, id)?,
    })
}

/// A fork that failed. `retained` holds a machine whose cleanup could not be confirmed.
struct Failed {
    status: Status,
    retained: Option<Box<dyn Instance>>,
}

impl From<Status> for Failed {
    fn from(status: Status) -> Self {
        Self {
            status,
            retained: None,
        }
    }
}

/// Stop a machine that is of no use any more, keeping it when it cannot be stopped.
fn abandon(mut instance: Box<dyn Instance>, status: Status) -> Failed {
    match instance.stop() {
        Ok(()) => status.into(),
        Err(error) => Failed {
            status: Status::internal(format!("{}; cleanup failed: {error}", status.message())),
            retained: Some(instance),
        },
    }
}

/// Run `argv` as guest root; anything but exit code 0 is an error.
fn guest_succeeds(instance: &dyn Instance, argv: &[&str]) -> Result<(), Status> {
    let run = instance
        .exec(
            argv.iter().map(|arg| (*arg).to_owned()).collect(),
            DEFAULT_EXEC,
            DEFAULT_OUTPUT,
        )
        .map_err(status_of)?;
    match run.status {
        ExitStatus::Code(0) => Ok(()),
        status => Err(Status::internal(format!(
            "`{}` in the guest failed: {status:?}",
            argv.join(" ")
        ))),
    }
}

/// The live machine a fork names by ID or by name; a string that is both is ambiguous.
fn resolve(registry: &Registry, source: &str) -> Result<Arc<Slot>, Status> {
    let by_id = registry.machines.get(source);
    let by_name = registry
        .machines
        .values()
        .find(|slot| slot.name == source && slot.state() != MachineState::Destroyed);
    match (by_id, by_name) {
        (Some(id), Some(name)) if id.id != name.id => Err(Status::invalid_argument(
            "source is the ID of one machine and the name of another",
        )),
        (Some(slot), _) | (None, Some(slot)) => Ok(slot.clone()),
        (None, None) => Err(Status::not_found("unknown machine")),
    }
}

/// The outcome of a request that was seen before, once its first run has finished.
fn replayed(original: &Slot) -> Result<wire::Machine, Status> {
    drop(original.resources.lock().unwrap());
    match original.state() {
        MachineState::Unspecified => {
            Err(Status::aborted("the original start of this request failed"))
        }
        _ => Ok(original.machine()),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Status> + Send + 'static,
) -> Result<Response<T>, Status> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Status::internal("machine task failed"))?
        .map(Response::new)
}

impl Inner {
    fn slot(&self, id: &str) -> Result<Arc<Slot>, Status> {
        self.registry
            .lock()
            .unwrap()
            .machines
            .get(id)
            .cloned()
            .ok_or_else(|| Status::not_found("unknown machine"))
    }

    fn bridge(
        &self,
        network: Option<&wire::BridgeNetwork>,
    ) -> Result<Option<BridgeAttachment>, Status> {
        match network {
            Some(network) if !self.bridges.contains(&network.bridge) => {
                Err(Status::invalid_argument("bridge is not approved"))
            }
            Some(network) => BridgeAttachment::new(&network.bridge)
                .map(Some)
                .map_err(status_of),
            None => Ok(None),
        }
    }

    /// Reserve `slot` under the registry lock: its name and a place under `max_machines`.
    /// A request_id seen before returns the machine it created, or ALREADY_EXISTS when its
    /// `fingerprint` changed.
    fn admit(
        &self,
        registry: &mut Registry,
        slot: &Arc<Slot>,
        request_id: &str,
        fingerprint: String,
    ) -> Result<Option<Arc<Slot>>, Status> {
        if let Some((previous, id)) = registry.replays.get(request_id) {
            if *previous != fingerprint {
                return Err(Status::already_exists(
                    "request_id was used with different input",
                ));
            }
            return registry.machines.get(id).cloned().map(Some).ok_or_else(|| {
                Status::failed_precondition("the machine of this request is not retained")
            });
        }
        let mut live = 0;
        for other in registry.machines.values() {
            if other.state() != MachineState::Destroyed {
                live += 1;
                if !slot.name.is_empty() && other.name == slot.name {
                    return Err(Status::already_exists("machine name is in use"));
                }
            }
        }
        if live >= self.max_machines {
            return Err(Status::resource_exhausted("machine capacity exhausted"));
        }
        registry.machines.insert(slot.id.clone(), slot.clone());
        registry
            .replays
            .insert(request_id.to_owned(), (fingerprint, slot.id.clone()));
        registry.replay_order.push_back(request_id.to_owned());
        if registry.replay_order.len() > RETAINED {
            let oldest = registry.replay_order.pop_front().unwrap();
            registry.replays.remove(&oldest);
        }
        Ok(None)
    }

    /// Release the reservation of a machine that never came up.
    fn discard(&self, slot: &Slot, request_id: &str) {
        let mut registry = self.registry.lock().unwrap();
        registry.machines.remove(&slot.id);
        registry.replays.remove(request_id);
        registry.replay_order.retain(|id| id != request_id);
    }

    fn start(&self, request: wire::StartRequest) -> Result<wire::Machine, Status> {
        if request.request_id.is_empty() || request.request_id.len() > 128 {
            return Err(Status::invalid_argument("request_id must be 1-128 bytes"));
        }
        if request.name.len() > 128 || request.name.chars().any(char::is_control) {
            return Err(Status::invalid_argument("invalid machine name"));
        }
        if request.disk_id.is_empty() {
            return Err(Status::invalid_argument("disk_id is required"));
        }
        let resources = MachineResources {
            cpus: request.cpus,
            memory_mib: request.memory_mib,
        };
        resources.validate().map_err(status_of)?;
        let timeout = bounded(
            request.start_timeout_ms,
            DEFAULT_START,
            MAX_START,
            "start_timeout_ms",
        )?;
        let bridge = self.bridge(request.network.as_ref())?;
        let slot = Slot::new(
            request.name.clone(),
            request.disk_id.clone(),
            bridge.as_ref(),
            resources,
            false,
        )
        .map_err(status_of)?;
        // Held from reservation to the end of the boot, so a replay waits for the outcome.
        let mut owned = slot.resources.lock().unwrap();
        let admitted = self.admit(
            &mut self.registry.lock().unwrap(),
            &slot,
            &request.request_id,
            format!("start {request:?}"),
        )?;
        if let Some(original) = admitted {
            drop(owned);
            return replayed(&original);
        }
        let discard = || self.discard(&slot, &request.request_id);
        let lease = match self.store.lease(&request.disk_id) {
            Ok(lease) => lease,
            Err(error) => {
                discard();
                return Err(status_of(error));
            }
        };
        match self.runtime.boot(lease.path(), resources, bridge, timeout) {
            Ok(instance) => {
                *owned = Resources {
                    instance: Some(instance),
                    _lease: Some(lease),
                };
                slot.set(MachineState::Running, String::new());
                Ok(slot.machine())
            }
            Err(BootFailure {
                message,
                retained: None,
            }) => {
                discard();
                Err(Status::internal(message))
            }
            Err(BootFailure {
                message,
                retained: Some(instance),
            }) => {
                *owned = Resources {
                    instance: Some(instance),
                    _lease: Some(lease),
                };
                slot.set(MachineState::CleanupFailed, message.clone());
                Err(Status::internal(format!(
                    "{message}; machine {} keeps its resources until it is destroyed",
                    slot.id
                )))
            }
        }
    }

    fn fork(&self, request: wire::ForkRequest) -> Result<wire::Machine, Status> {
        if request.request_id.is_empty() || request.request_id.len() > 128 {
            return Err(Status::invalid_argument("request_id must be 1-128 bytes"));
        }
        if request.name.len() > 128 || request.name.chars().any(char::is_control) {
            return Err(Status::invalid_argument("invalid machine name"));
        }
        if request.source.is_empty() {
            return Err(Status::invalid_argument("source is required"));
        }
        let timeout = bounded(
            request.start_timeout_ms,
            DEFAULT_START,
            MAX_START,
            "start_timeout_ms",
        )?;
        let bridge = self.bridge(request.network.as_ref())?;
        let mut registry = self.registry.lock().unwrap();
        let source = resolve(&registry, &request.source)?;
        let shape = MachineResources {
            cpus: match request.cpus {
                0 => source.shape.cpus,
                cpus => cpus,
            },
            memory_mib: match request.memory_mib {
                0 => source.shape.memory_mib,
                memory_mib => memory_mib,
            },
        };
        shape.validate().map_err(status_of)?;
        let slot = Slot::new(
            request.name.clone(),
            source.disk_id.clone(),
            bridge.as_ref(),
            shape,
            true,
        )
        .map_err(status_of)?;
        // Held from reservation to the end of the boots, so a replay waits for the outcome.
        let mut owned = slot.resources.lock().unwrap();
        // The source is part of the input by identity, so a name that moved is a new request.
        let fingerprint = format!(
            "fork {} {:?}",
            source.id,
            wire::ForkRequest {
                source: String::new(),
                ..request.clone()
            }
        );
        let admitted = self.admit(&mut registry, &slot, &request.request_id, fingerprint)?;
        drop(registry);
        if let Some(original) = admitted {
            drop(owned);
            return replayed(&original);
        }
        let discard = || self.discard(&slot, &request.request_id);
        // The child's chain runs through the source's base disk.
        let lease = match self.store.lease(&source.disk_id) {
            Ok(lease) => lease,
            Err(error) => {
                discard();
                return Err(status_of(error));
            }
        };
        match self.fork_child(&source, shape, bridge, timeout) {
            Ok(instance) => {
                *owned = Resources {
                    instance: Some(instance),
                    _lease: Some(lease),
                };
                slot.set(MachineState::Running, String::new());
                Ok(slot.machine())
            }
            Err(Failed {
                status,
                retained: None,
            }) => {
                discard();
                Err(status)
            }
            Err(Failed {
                status,
                retained: Some(instance),
            }) => {
                *owned = Resources {
                    instance: Some(instance),
                    _lease: Some(lease),
                };
                slot.set(MachineState::CleanupFailed, status.message().to_owned());
                Err(Status::internal(format!(
                    "{}; machine {} keeps its resources until it is destroyed",
                    status.message(),
                    slot.id
                )))
            }
        }
    }

    /// Freeze the source's disk, then boot a child from it twice: first without a network to
    /// give it a new identity, then for real. The source is locked only while it is frozen.
    fn fork_child(
        &self,
        source: &Slot,
        shape: MachineResources,
        bridge: Option<BridgeAttachment>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, Failed> {
        let view = {
            let mut owned = source.resources.lock().unwrap();
            source.require(MachineState::Running)?;
            if !source.mac.is_empty() {
                return Err(Status::failed_precondition(
                    "a machine attached to a bridge cannot be forked",
                )
                .into());
            }
            if !self.runtime.live_disk_capture() {
                return Err(Status::failed_precondition(
                    "live disk capture is unavailable on this host",
                )
                .into());
            }
            let instance = owned
                .instance
                .as_mut()
                .expect("a running machine has its instance");
            guest_succeeds(&**instance, &["sync"])?;
            let view = instance.capture(timeout).map_err(status_of)?;
            source.frozen.store(true, Ordering::SeqCst);
            view
        };
        let boot = |failure: BootFailure| Failed {
            status: Status::internal(failure.message),
            retained: failure.retained,
        };
        let mut first = self
            .runtime
            .boot_view(view, shape, None, timeout)
            .map_err(boot)?;
        let reset = guest_succeeds(&*first, &["/bin/sh", "-c", RESET_IDENTITY])
            .and_then(|()| first.shutdown(STOP_TIMEOUT).map_err(status_of))
            .and_then(|()| first.freeze_stopped().map_err(status_of));
        let reset = match reset {
            Ok(reset) => reset,
            Err(status) => return Err(abandon(first, status)),
        };
        if let Err(error) = first.stop() {
            return Err(Failed {
                status: status_of(error),
                retained: Some(first),
            });
        }
        drop(first);
        self.runtime
            .boot_view(reset, shape, bridge, timeout)
            .map_err(boot)
    }

    fn exec(&self, request: wire::ExecRequest) -> Result<wire::ExecResult, Status> {
        let argv = match (request.argv.is_empty(), request.shell.is_empty()) {
            (false, true) if !request.argv[0].is_empty() => request.argv,
            (true, false) => vec!["/bin/sh".into(), "-c".into(), request.shell],
            _ => {
                return Err(Status::invalid_argument(
                    "exactly one of a non-empty argv and shell is required",
                ));
            }
        };
        let timeout = bounded(request.timeout_ms, DEFAULT_EXEC, MAX_EXEC, "timeout_ms")?;
        let max_output = match request.max_output_bytes as usize {
            0 => DEFAULT_OUTPUT,
            n if n > MAX_OUTPUT => {
                return Err(Status::invalid_argument(format!(
                    "max_output_bytes exceeds {MAX_OUTPUT}"
                )));
            }
            n => n,
        };
        let slot = self.slot(&request.machine_id)?;
        let owned = slot.resources.lock().unwrap();
        slot.require(MachineState::Running)?;
        let run = owned
            .instance
            .as_ref()
            .expect("a running machine has its instance")
            .exec(argv, timeout, max_output)
            .map_err(status_of)?;
        Ok(wire::ExecResult {
            outcome: Some(match run.status {
                ExitStatus::Code(code) => wire::exec_result::Outcome::Code(code),
                ExitStatus::Signal(signal) => wire::exec_result::Outcome::Signal(signal),
            }),
            stdout: run.stdout.bytes,
            stderr: run.stderr.bytes,
            stdout_truncated: run.stdout.truncated,
            stderr_truncated: run.stderr.truncated,
        })
    }

    fn stop(&self, id: &str) -> Result<wire::Machine, Status> {
        let slot = self.slot(id)?;
        let mut owned = slot.resources.lock().unwrap();
        match slot.state() {
            MachineState::Stopped => {}
            MachineState::Running => {
                owned
                    .instance
                    .as_mut()
                    .expect("a running machine has its instance")
                    .shutdown(STOP_TIMEOUT)
                    .map_err(status_of)?;
                slot.set(MachineState::Stopped, String::new());
            }
            state => {
                return Err(Status::failed_precondition(format!(
                    "machine is {}",
                    state.as_str_name()
                )));
            }
        }
        Ok(slot.machine())
    }

    fn seal(&self, request: wire::SealRequest) -> Result<wire::Disk, Status> {
        crate::system_disks::valid_name(&request.disk_id).map_err(status_of)?;
        let timeout = bounded(request.timeout_ms, DEFAULT_SEAL, MAX_SEAL, "timeout_ms")?;
        let slot = self.slot(&request.machine_id)?;
        let mut owned = slot.resources.lock().unwrap();
        slot.require(MachineState::Running)?;
        if slot.frozen.load(Ordering::SeqCst) {
            return Err(Status::failed_precondition(
                "a machine that was forked from, or is a fork, cannot be sealed",
            ));
        }
        if self.store.manifest(&request.disk_id).is_ok() {
            return Err(Status::already_exists("disk already exists"));
        }
        let instance = owned
            .instance
            .as_mut()
            .expect("a running machine has its instance");
        let sealed = instance.seal(&self.store, &request.disk_id, &slot.disk_id, timeout);
        // A seal that fails before power off leaves the guest running; otherwise it is stopped.
        if sealed.is_ok() || !instance.running() {
            slot.set(MachineState::Stopped, String::new());
        }
        let manifest = sealed.map_err(status_of)?;
        disk(&self.store, &manifest.id).map_err(status_of)
    }

    fn destroy(&self, id: &str) -> Result<wire::Machine, Status> {
        let slot = self.slot(id)?;
        let mut owned = slot.resources.lock().unwrap();
        if slot.state() == MachineState::Destroyed {
            return Ok(slot.machine());
        }
        if let Some(instance) = owned.instance.as_mut()
            && let Err(error) = instance.stop()
        {
            slot.set(MachineState::CleanupFailed, error.to_string());
            return Ok(slot.machine());
        }
        *owned = Resources {
            instance: None,
            _lease: None,
        };
        slot.set(MachineState::Destroyed, String::new());
        let mut registry = self.registry.lock().unwrap();
        registry.destroyed.push_back(slot.id.clone());
        if registry.destroyed.len() > RETAINED {
            let oldest = registry.destroyed.pop_front().unwrap();
            registry.machines.remove(&oldest);
        }
        Ok(slot.machine())
    }
}

#[tonic::async_trait]
impl Machines for Service {
    async fn negotiate(
        &self,
        _: Request<wire::NegotiateRequest>,
    ) -> Result<Response<wire::NegotiateResponse>, Status> {
        let inner = self.inner()?;
        Ok(Response::new(wire::NegotiateResponse {
            system_disks: true,
            bridge_network: !inner.bridges.is_empty(),
            bridges: inner.bridges.clone(),
            live_disk_capture: inner.runtime.live_disk_capture(),
        }))
    }

    async fn open_disk(
        &self,
        request: Request<wire::DiskRef>,
    ) -> Result<Response<wire::Disk>, Status> {
        let inner = self.inner()?;
        let id = request.into_inner().disk_id;
        blocking(move || {
            inner.store.verify(&id).map_err(status_of)?;
            disk(&inner.store, &id).map_err(status_of)
        })
        .await
    }

    async fn start(
        &self,
        request: Request<wire::StartRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let request = request.into_inner();
        blocking(move || inner.start(request)).await
    }

    async fn fork(
        &self,
        request: Request<wire::ForkRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let request = request.into_inner();
        blocking(move || inner.fork(request)).await
    }

    async fn inspect(
        &self,
        request: Request<wire::MachineRef>,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let slot = inner.slot(&request.into_inner().machine_id)?;
        Ok(Response::new(slot.machine()))
    }

    async fn exec(
        &self,
        request: Request<wire::ExecRequest>,
    ) -> Result<Response<wire::ExecResult>, Status> {
        let inner = self.inner()?;
        let request = request.into_inner();
        blocking(move || inner.exec(request)).await
    }

    async fn stop(
        &self,
        request: Request<wire::MachineRef>,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let id = request.into_inner().machine_id;
        blocking(move || inner.stop(&id)).await
    }

    async fn seal(
        &self,
        request: Request<wire::SealRequest>,
    ) -> Result<Response<wire::Disk>, Status> {
        let inner = self.inner()?;
        let request = request.into_inner();
        blocking(move || inner.seal(request)).await
    }

    async fn destroy(
        &self,
        request: Request<wire::MachineRef>,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let id = request.into_inner().machine_id;
        blocking(move || inner.destroy(&id)).await
    }
}

#[cfg(test)]
#[path = "../../tests/unit/host_grpc_machines.rs"]
mod tests;
