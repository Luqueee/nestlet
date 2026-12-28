//! `nestlet.machines.v1.MachinesService`: machines booted from sealed system disks.
//!
//! Machines live for the host session. Every blocking QEMU or guest call runs on the blocking
//! pool, and a dropped host drops its workspaces, which stops them.
// tonic's `Status` is the error type of every handler here.
#![allow(clippy::result_large_err)]
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nestlet_vmm::sys;
use prost::Message as _;
use sha2::{Digest, Sha256};
use tokio_stream::{Stream, StreamExt};
use tonic::{Code, Request, Response, Status};

use super::faults;
use super::reason::{self, ErrorReason};
use crate::build::BuildSettings;
use crate::build::context::{ContextError, ContextWriter};
use crate::disk_snapshots::{DiskFiles, SnapshotStore};
use crate::kept::{KeptMachine, MachineStore};
use crate::volumes::check_mount_paths;
use crate::{
    Checkpoint, DiskLease, DiskManifest, ExitStatus, FrozenDisk, ImageCatalog, ImagePin,
    MachineResources, MemoryImage, NetworkConfig, Registries, SystemDiskStore, TcpForward,
    VolumeStore,
};
#[cfg(test)]
use crate::{PullLimits, Reference, pull_layout};
use addressing::{NAT_GUEST, Nat, Planned, Reservation, loopback_port};
#[cfg(test)]
use images::pull_status;
use mounts::{DirectoryMount, MountSource, Mounted, directories_of, normalize_mounts};
#[cfg(feature = "fault-injection")]
pub(in crate::host_grpc) use process::Events;
pub(in crate::host_grpc) use process::ProcessHost;
use process::Procs;
use qemu::Capture;
#[cfg(all(test, target_os = "linux"))]
use shutdown::kill_processes;
use shutdown::{Gate, StreamGuard};
#[cfg(test)]
use snapshots::host_seconds;
use snapshots::{SnapshotReplay, SnapshotSlot};
use wire::{MachineState, machines_service_server::MachinesService};

pub(crate) mod wire {
    tonic::include_proto!("nestlet.machines.v1");
}

/// Replay ids and destroyed machines remembered per host session.
const RETAINED: usize = 1024;
/// How long a failed command waits to learn whether its guest exited.
const EXIT_GRACE: Duration = Duration::from_secs(3);
const DEFAULT_START: Duration = Duration::from_secs(120);
const DEFAULT_NETWORK: Duration = Duration::from_secs(30);
const MAX_START: Duration = Duration::from_secs(600);
const DEFAULT_EXEC: Duration = Duration::from_secs(60);
const MAX_EXEC: Duration = Duration::from_secs(600);
const DEFAULT_SEAL: Duration = Duration::from_secs(120);
const MAX_SEAL: Duration = Duration::from_secs(600);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_OUTPUT: usize = 64 * 1024;
/// For commands nobody can cancel.
static NEVER: AtomicBool = AtomicBool::new(false);
/// A file is held whole in the host while it moves; this is what ReadFile and WriteFile accept.
const MAX_FILE: u64 = 64 * 1024 * 1024;
const DEFAULT_FILE: u64 = 16 * 1024 * 1024;
const FILE_CHUNK: usize = 1024 * 1024;
/// Both streams fit in one gRPC message under the common 4 MiB client limit.
const MAX_OUTPUT: usize = 1024 * 1024;
/// What a fork's child runs, as guest root, before it first touches a network: a fresh
/// machine ID and SSH host keys that the guest regenerates on its next boot.
const RESET_IDENTITY: &str = "truncate -s 0 /etc/machine-id && rm -f /etc/ssh/ssh_host_* && sync";
const GUEST_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// A failed boot. `retained` holds the machine when its cleanup could not be confirmed.
pub(super) struct BootFailure {
    pub(super) message: String,
    /// The TAP could not be created or attached: the host's setup, not an internal fault.
    pub(super) network_unavailable: bool,
    pub(super) retained: Option<Box<dyn Instance>>,
}

/// A volume image to attach and the guest path to mount it at.
pub(super) struct VolumeMount {
    pub(super) image: PathBuf,
    pub(super) guest_path: String,
}

/// What a machine that runs an image boots from.
#[derive(Clone, Copy, Debug)]
pub(super) enum ImageSource<'a> {
    /// The OCI layout of the image, whose root filesystem is prepared when it is not yet.
    Layout(&'a Path),
    /// The disk of a snapshot, with its base beside it.
    Disk(&'a Path),
}

/// The QEMU-facing part, replaceable in tests.
pub(super) trait Runtime: Send + Sync + 'static {
    /// Keep run files and captured views under `dir`, this host's private scratch directory.
    fn use_scratch(&mut self, _dir: &Path) {}
    /// The system of a host that runs machines from images, copies their disks if it can, and does
    /// nothing else: its refusals of the rest name it.
    fn limited(&self) -> Option<&'static str> {
        None
    }
    /// Whether this host can serve directory mounts, or why not.
    fn directories(&self) -> io::Result<()>;
    /// Copy the contents of `source` into the existing, empty `destination` with no more
    /// authority than `owner`. Nothing in `source` is changed.
    fn copy_directory(&self, owner: u32, source: &Path, destination: &Path) -> io::Result<()>;
    /// Boot `disk` with `volumes` mounted and return once the guest accepts control, within
    /// `timeout`.
    fn boot(
        &self,
        disk: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        volumes: &[VolumeMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.boot_system(disk, resources, network, volumes, &[], timeout)
    }
    /// As [`Self::boot`], also mounting `directories` over virtio-fs.
    fn boot_system(
        &self,
        disk: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        volumes: &[VolumeMount],
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure>;
    /// Boot the root filesystem of `source`, offline unless `network` asks for user-mode
    /// networking, and return once the guest accepts control, within `timeout`. Commands run inside the image. With `kept`, the machine's disks
    /// live in that directory, with their base disks linked into it, so that the machine
    /// can outlive the host (see [`Instance::keep`]).
    fn boot_image(
        &self,
        source: ImageSource<'_>,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        kept: Option<&Path>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure>;
    /// Take over a machine a previous host kept in `kept`, as a stopped machine that can
    /// restart. `NotFound` or `InvalidData` mean the files are damaged.
    fn adopt(
        &self,
        _kept: &Path,
        _resources: MachineResources,
        _network: Option<NetworkConfig>,
    ) -> io::Result<Box<dyn Instance>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this runtime cannot keep machines",
        ))
    }
    /// Writes the files system of the image at `layout` and the files system of a machine
    /// that booted it (`overlay`, as [`Instance::copy_image_disk`] copied it) as raw disk
    /// images at `base` and `top`, which must not exist.
    fn flatten_for_commit(
        &self,
        layout: &Path,
        overlay: &Path,
        base: &Path,
        top: &Path,
    ) -> io::Result<()>;
    /// Write what `view` shows as a disk that depends on no other at `to`, which must not exist.
    fn flatten(&self, view: &Path, to: &Path, timeout: Duration) -> io::Result<()>;
    /// Make the disk that [`Instance::export_image_disk`] left in `dir` depend only on the base
    /// beside it.
    fn settle_image_disk(&self, dir: &Path, timeout: Duration) -> io::Result<()>;
    /// Whether instances can freeze their running disk (see [`Instance::capture`]).
    fn live_disk_capture(&self) -> bool;
    /// Boot a machine that continues from `view`, which the machine keeps alive.
    fn boot_view(
        &self,
        view: Arc<FrozenDisk>,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure>;
    /// Whether instances can save and restore their memory (see [`Instance::checkpoint`]).
    fn memory_checkpoint(&self) -> bool;
    /// What a restore must find unchanged on this host, as sorted property and value pairs.
    fn compatibility(&self) -> io::Result<Vec<(String, String)>>;
    /// SIGKILL the processes of every machine (QEMU, helpers), and no other child of this one.
    fn kill_processes(&self) -> io::Result<()>;
    /// Boot a machine that continues from `view` and the memory in `image`, with the
    /// `resources` of the snapshot and no network. Never a cold boot. The `directories` are the
    /// ones of the saved machine, in the same order; the guest mounts them again.
    fn restore(
        &self,
        view: Arc<FrozenDisk>,
        image: MemoryImage,
        resources: MachineResources,
        directories: &[DirectoryMount],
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
    /// Runs `argv` as guest root. Once `cancel` is set the command is stopped and the call
    /// ends with `ErrorKind::Interrupted`.
    fn exec(
        &self,
        argv: Vec<String>,
        timeout: Duration,
        max_output: usize,
        cancel: &AtomicBool,
    ) -> io::Result<Execution>;
    /// The bytes of a regular file of at most `max` bytes under the machine's file root.
    fn read_file(&self, path: &str, max: u64) -> io::Result<Vec<u8>>;
    /// Creates or replaces a regular file under the machine's file root.
    fn write_file(&self, path: &str, mode: u32, data: Vec<u8>) -> io::Result<u64>;
    /// Tells the guest to flush what it has written, then copies the files system of a machine
    /// that runs an image to `to` at one paused instant and lets it run again.
    fn copy_image_disk(&mut self, to: &Path, timeout: Duration) -> io::Result<()>;
    /// As [`Self::copy_image_disk`], into `dir` together with the disks the copy depends on.
    /// [`Runtime::settle_image_disk`] finishes it, which does not need the machine.
    fn export_image_disk(&mut self, dir: &Path, timeout: Duration) -> io::Result<()>;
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
    /// Save the running disk and memory under `directory`, which must not exist, and keep
    /// running. The caller quiesces the guest first.
    fn checkpoint(&mut self, directory: &Path, timeout: Duration) -> io::Result<Checkpoint>;
    /// After `shutdown`, keep the final disk as a view.
    fn freeze_stopped(&mut self) -> io::Result<Arc<FrozenDisk>>;
    /// After `shutdown`, release the instance but leave its disks for [`Runtime::adopt`].
    fn keep(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this instance cannot be kept",
        ))
    }
    /// Whether a stopped instance can boot its disks again.
    fn restartable(&self) -> bool;
    /// After `shutdown`, cold-boot the retained disks and return once the guest accepts
    /// control. On failure the new VM is gone again and the disks are still retained.
    fn restart(&mut self, timeout: Duration) -> io::Result<()>;
    /// Release everything; idempotent once it has succeeded.
    fn stop(&mut self) -> io::Result<()>;
    fn running(&mut self) -> bool;
    /// The VM exited without being asked to: a guest that powered off or crashed. Its retained
    /// disks can boot again.
    fn exited(&mut self) -> bool;
    fn metrics_session(&self) -> Option<Arc<crate::control::GuestSession>> {
        None
    }

    /// How the guest runs foreground processes, or why it cannot: no guest control.
    fn processes(&self) -> io::Result<Arc<dyn ProcessHost>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the guest cannot run foreground processes",
        ))
    }
    /// The guest's LAN protocol, or why it cannot be spoken: no guest control, or an agent
    /// too old for it.
    fn lan(&self) -> io::Result<Arc<dyn network::Lan>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the guest cannot report its network",
        ))
    }
}

struct Info {
    state: MachineState,
    cleanup_failure: String,
    started: Option<Instant>,
}

/// What a machine owns. The instance drops before the lease that pins its disk.
#[derive(Default)]
struct Resources {
    instance: Option<Box<dyn Instance>>,
    /// The host directories behind its mounts, in order. Held until the machine has stopped;
    /// after the instance, whose VM and daemons must be gone first.
    mounts: Vec<MountSource>,
    /// The static address held on a bridge, released with the volumes.
    address: Option<Reservation>,
    _lease: Option<DiskLease>,
    /// Keeps the booted image from being deleted; after the instance, like the lease.
    _image: Option<ImagePin>,
    /// The files of the snapshot or fork its disk continues from. Machines forked from this one
    /// hold them too.
    base: Option<Arc<DiskFiles>>,
}

/// A machine's network as requested.
struct LanSlot {
    plan: network::Plan,
    /// The static address held on a bridge while the machine runs.
    address: Option<(String, Ipv4Addr)>,
}

/// The user a request acts for: the peer of its connection on a socket, the host's own user
/// for a call made inside the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Caller(pub u32);

impl Caller {
    pub(super) fn of<T>(request: &Request<T>) -> Self {
        let uid = request
            .extensions()
            .get::<Self>()
            .map(|caller| caller.0)
            .or_else(|| {
                // Windows sockets do not say who connected.
                #[cfg(windows)]
                return None;
                #[cfg(unix)]
                request
                    .extensions()
                    .get::<tonic::transport::server::UdsConnectInfo>()
                    .and_then(|info| info.peer_cred)
                    .map(|credentials| credentials.uid())
            })
            .unwrap_or_else(sys::user_id);
        Self(uid)
    }
}

/// The key of something a user names (a request ID, a snapshot) in a map every user shares: two
/// users' `a` are two things. `\0` is not a name character.
fn scoped(caller: Caller, name: &str) -> String {
    format!("{}\0{name}", caller.0)
}

struct Slot {
    id: String,
    /// The user who created it; every call that names the machine must come from that user.
    uid: u32,
    name: String,
    disk_id: String,
    /// Digest of the image it booted; empty for a system disk.
    image_digest: String,
    /// The reference the machine was started from; empty for a system disk.
    image_reference: String,
    mac: String,
    /// Attached to user-mode NAT, which a memory snapshot cannot restore.
    nat: bool,
    /// What the guest is told about its NIC at every boot; `None` without a network.
    lan: Option<LanSlot>,
    /// The latest observation of that NIC.
    net: Mutex<network::Cell>,
    /// What the machine was started with; a fork inherits it.
    shape: MachineResources,
    /// The disk was captured for a fork or a snapshot, or the machine booted from a captured
    /// view: it can no longer be sealed.
    frozen: AtomicBool,
    /// Booted from a captured view (a fork or a restore) rather than from a sealed disk.
    derived: bool,
    /// The guest confirmed its clock after a restore.
    clock_refreshed: AtomicBool,
    info: Mutex<Info>,
    /// The volume mounts of a running machine, as requested; empty once it has stopped.
    mounts: Mutex<Vec<wire::Mount>>,
    /// The loopback endpoint the VM was started with, set once it is running; reported only
    /// while the machine is RUNNING.
    forward: Mutex<Option<wire::TcpEndpoint>>,
    /// How long the machine lives without an attached owner: from its creation or last change
    /// (the first owner attaches after creation), and from the end of its owner's stream.
    grace: Duration,
    deadline: Mutex<Instant>,
    owner: Mutex<Owner>,
    /// Notifies the owner stream of a change of state or of owner.
    changes: tokio::sync::watch::Sender<()>,
    /// The foreground processes of a running machine; ended before its guest goes away.
    procs: Arc<Procs>,
    /// The renewable lease, when the machine was created in that ownership mode.
    lease: workload::Lease,
    /// Created with `OWNERSHIP_MODE_DETACHED`: no owner stream, grace or lease; it lives until
    /// deleted or until the host stops without being able to keep it.
    detached: AtomicBool,
    /// Registry entry and directory of a machine that outlives the host; see [`crate::kept`].
    kept: Mutex<Option<KeptMachine>>,
    /// The primary workload; at most one per machine.
    workload: Mutex<Option<workload::Record>>,
    /// Held for the whole of any blocking operation on the machine.
    resources: Mutex<Resources>,
    /// Test-only faults for this machine; inert without the `fault-injection` feature.
    faults: Arc<faults::Machine>,
}

/// The stream that keeps a machine alive; a newer one replaces it.
#[derive(Default)]
struct Owner {
    epoch: u64,
    attached: bool,
}

impl Slot {
    #[allow(clippy::too_many_arguments)]
    fn new(
        uid: u32,
        name: String,
        disk_id: String,
        (image_digest, image_reference): (String, String),
        planned: Option<&Planned>,
        shape: MachineResources,
        frozen: bool,
        grace: Duration,
    ) -> io::Result<Arc<Self>> {
        let network = planned.and_then(|planned| planned.config.as_ref());
        let bridge = network.and_then(|network| network.bridge.as_ref());
        Ok(Arc::new(Self {
            id: new_id()?,
            uid,
            faults: faults::Machine::new(&name),
            name,
            disk_id,
            image_digest,
            image_reference,
            mac: bridge
                .map(crate::BridgeAttachment::mac_string)
                .unwrap_or_else(|| {
                    if network.is_some() {
                        nestlet_vmm::USER_NETWORK_MAC.to_owned()
                    } else {
                        String::new()
                    }
                }),
            nat: network.is_some_and(|network| network.bridge.is_none()),
            lan: planned.and_then(|planned| {
                planned.lan.clone().map(|plan| LanSlot {
                    plan,
                    address: planned.address.clone(),
                })
            }),
            net: Mutex::default(),
            shape,
            frozen: AtomicBool::new(frozen),
            derived: frozen,
            clock_refreshed: AtomicBool::new(false),
            info: Mutex::new(Info {
                state: MachineState::Unspecified,
                cleanup_failure: String::new(),
                started: None,
            }),
            mounts: Mutex::default(),
            forward: Mutex::default(),
            grace,
            deadline: Mutex::new(Instant::now() + grace),
            owner: Mutex::default(),
            changes: tokio::sync::watch::channel(()).0,
            procs: Arc::default(),
            lease: workload::Lease::default(),
            detached: AtomicBool::new(false),
            kept: Mutex::new(None),
            workload: Mutex::default(),
            resources: Mutex::new(Resources::default()),
        }))
    }

    fn state(&self) -> MachineState {
        self.info.lock().unwrap().state
    }

    /// A running machine whose VM is gone becomes stopped, so that it can be restarted or
    /// destroyed; the caller's operation then fails. The call holds the machine's lock.
    fn reconcile(&self, owned: &mut Resources) -> Result<(), Status> {
        let gone = self.state() == MachineState::Running
            && owned
                .instance
                .as_mut()
                .is_some_and(|instance| instance.exited());
        if gone {
            self.release_stopped(owned);
            self.set(MachineState::Stopped, String::new());
            return Err(reason::failed_precondition("the guest exited"));
        }
        self.require(MachineState::Running)
    }

    /// Give the machine a full grace more before it can be reclaimed without an owner.
    fn extend(&self) {
        *self.deadline.lock().unwrap() = Instant::now() + self.grace;
    }

    /// A new owner replaces the previous one, whose stream ends. Returns its epoch.
    fn attach(&self) -> u64 {
        let mut owner = self.owner.lock().unwrap();
        owner.epoch += 1;
        owner.attached = true;
        let epoch = owner.epoch;
        drop(owner);
        self.changes.send_replace(());
        epoch
    }

    fn owned_by(&self, epoch: u64) -> bool {
        let owner = self.owner.lock().unwrap();
        owner.attached && owner.epoch == epoch
    }

    /// Who keeps a new machine alive.
    fn own(&self, ownership: wire::OwnershipMode, grace: Duration) {
        match ownership {
            wire::OwnershipMode::Lease => self.lease.enable(grace),
            wire::OwnershipMode::Detached => self.detached.store(true, Ordering::Relaxed),
            _ => {}
        }
    }

    /// The owner's stream ended. A stream that was replaced leaves the newer owner alone.
    fn detach(&self, epoch: u64) {
        let mut owner = self.owner.lock().unwrap();
        if owner.epoch == epoch {
            owner.attached = false;
            self.extend();
        }
    }

    /// Nobody owns the machine and its grace has passed.
    fn unowned_since(&self, now: Instant) -> bool {
        !self.lease.is_set()
            && !self.detached.load(Ordering::Relaxed)
            && !self.owner.lock().unwrap().attached
            && *self.deadline.lock().unwrap() <= now
    }

    fn set(&self, state: MachineState, cleanup_failure: String) {
        self.extend();
        let mut info = self.info.lock().unwrap();
        let started = if state == MachineState::Running {
            if info.state == MachineState::Running {
                info.started
            } else {
                Some(Instant::now())
            }
        } else {
            None
        };
        *info = Info {
            state,
            cleanup_failure,
            started,
        };
        drop(info);
        self.changes.send_replace(());
    }

    fn machine(&self) -> wire::Machine {
        let info = self.info.lock().unwrap();
        wire::Machine {
            machine_id: self.id.clone(),
            name: self.name.clone(),
            disk_id: self.disk_id.clone(),
            image_digest: self.image_digest.clone(),
            image_reference: self.image_reference.clone(),
            state: info.state as i32,
            mac: self.mac.clone(),
            cleanup_failure: if info.cleanup_failure.is_empty() {
                String::new()
            } else {
                "machine cleanup failed".to_owned()
            },
            mounts: self.mounts.lock().unwrap().clone(),
            network: self
                .lan
                .as_ref()
                .map(|lan| self.net.lock().unwrap().status(&lan.plan)),
            forward: if info.state == MachineState::Running {
                self.forward.lock().unwrap().clone()
            } else {
                None
            },
            workload: self
                .workload
                .lock()
                .unwrap()
                .as_ref()
                .map(workload::Record::wire),
            ownership_mode: if self.lease.is_set() {
                wire::OwnershipMode::Lease
            } else if self.detached.load(Ordering::Relaxed) {
                wire::OwnershipMode::Detached
            } else {
                wire::OwnershipMode::Stream
            } as i32,
            lease_remaining_ms: self.lease.remaining_ms(Instant::now()),
        }
    }

    /// Ask the guest about its NIC now and keep the answer.
    fn refresh_network(&self) {
        let Some(lan) = &self.lan else { return };
        let Some(link) = self.net.lock().unwrap().link() else {
            return;
        };
        let outcome = link.observe(&lan.plan.mac, network::ASK);
        let mut cell = self.net.lock().unwrap();
        // A machine that stopped meanwhile has nobody to ask any more.
        if cell.link().is_some() {
            cell.record(outcome);
        }
    }

    /// Keep observing the machine's NIC for as long as the machine exists. The thread holds
    /// the machine only while it asks.
    fn watch(slot: &Arc<Self>) {
        if slot.lan.is_none() {
            return;
        }
        let slot = Arc::downgrade(slot);
        let _ = std::thread::Builder::new()
            .name("nestlet-network".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(network::WATCH_POLL);
                    let Some(slot) = slot.upgrade() else { return };
                    if slot.state() == MachineState::Destroyed {
                        return;
                    }
                    slot.refresh_network();
                }
            });
    }

    /// End the machine's ownership of its volumes and address. Only after its VM has exited.
    fn release_stopped(&self, owned: &mut Resources) {
        self.mark_clean(true);
        self.net.lock().unwrap().detach();
        owned.mounts.clear();
        owned.address = None;
        self.mounts.lock().unwrap().clear();
    }

    /// Record whether no VM of a kept machine runs, so that a host that dies now knows.
    fn mark_clean(&self, clean: bool) {
        if let Some(kept) = self.kept.lock().unwrap().as_ref()
            && let Err(error) = kept.set_clean(clean)
        {
            eprintln!("nestletd: machine {}: {error}", self.id);
        }
    }

    /// Seals, checkpoints and clones work on a sealed system disk, which an image machine lacks.
    /// The sealed disk the machine itself was started from; empty for any other machine.
    fn reported_disk(&self) -> String {
        if self.derived {
            String::new()
        } else {
            self.disk_id.clone()
        }
    }

    fn require_system_disk(&self, action: &str) -> Result<(), Status> {
        if self.image_digest.is_empty() {
            return Ok(());
        }
        Err(reason::status(
            Code::FailedPrecondition,
            ErrorReason::UnsupportedForImageMachines,
            format!(
                "unsupported for image machines: a machine booted from an image cannot be {action}"
            ),
            &[("action", action)],
        ))
    }

    fn require(&self, wanted: MachineState) -> Result<(), Status> {
        let state = self.state();
        (state == wanted).then_some(()).ok_or_else(|| {
            reason::failed_precondition(format!("machine is {}", state.as_str_name()))
        })
    }
}

#[derive(Clone)]
enum Outcome {
    Machine(Box<wire::Machine>),
    Disk(wire::Disk),
}

#[derive(Default)]
struct Registry {
    machines: BTreeMap<String, Arc<Slot>>,
    snapshots: BTreeMap<String, Arc<SnapshotSlot>>,
    /// request_id to a fingerprint of its input and the snapshot it created.
    snapshot_replays: BTreeMap<String, (String, SnapshotReplay)>,
    snapshot_replay_order: VecDeque<String>,
    /// request_id to a fingerprint of its input and the machine it created.
    replays: BTreeMap<String, (String, String)>,
    replay_order: VecDeque<String>,
    /// request_id to a fingerprint of its input and the outcome of a finished Seal or Restart.
    outcomes: BTreeMap<String, (String, Outcome)>,
    outcome_order: VecDeque<String>,
    destroyed: VecDeque<String>,
}

struct Inner {
    runtime: Box<dyn Runtime>,
    store: SystemDiskStore,
    volumes: Arc<VolumeStore>,
    images: ImageCatalog,
    disk_snapshots: SnapshotStore,
    /// This host's large transient files (snapshots, run files, build work), in a directory of
    /// its own on the store's file system. Never shared with another host.
    scratch: PathBuf,
    scratch_owner: crate::system_disks::HostScratch,
    registries: Registries,
    /// The prepared disks and the bytes they and the images may take before pulled ones go.
    #[cfg(target_os = "linux")]
    eviction: Option<(PathBuf, u64)>,
    /// Present when the host can build images.
    build: Option<BuildSettings>,
    /// Builds share one cache and each takes the whole build VM, so they take turns.
    build_turn: Mutex<()>,
    /// Pulls in progress; a few at once bound bandwidth and staging disk.
    pulls: AtomicUsize,
    /// One lock per reference being pulled for a machine start.
    pull_turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    bridges: Vec<String>,
    /// What `network { dhcp }` and an empty bridge name resolve to; one of `bridges`.
    default_bridge: Option<String>,
    /// Whether user-mode NAT is offered.
    nat: Nat,
    /// The backend can forward a host loopback port to a NAT guest.
    tcp_forward: bool,
    /// Image machines run processes in the isolated PID namespace of a workspace.
    guest_statistics: bool,
    #[cfg(target_os = "linux")]
    tap_source: nestlet_vmm::tap::TapSource,
    /// Static addresses held per bridge, from admission until the machine has stopped.
    addresses: Arc<Mutex<BTreeSet<(String, Ipv4Addr)>>>,
    max_machines: usize,
    /// The most machines one user may hold at once; none by default.
    max_per_user: Option<usize>,
    /// A system host: image tags have owners.
    system: bool,
    ephemeral: bool,
    /// How long a machine lives without an owner stream; see [`reclaim_bound`].
    grace: Duration,
    registry: Mutex<Registry>,
    /// Where detached image machines that survive a host stop are registered.
    kept: Option<Arc<MachineStore>>,
    /// Whether the host is shutting down, and how many operations that boot a VM are running.
    gate: Mutex<Gate>,
    stream_shutdown: tokio::sync::watch::Sender<bool>,
}

async fn send_stream<T>(
    sender: &tokio::sync::mpsc::Sender<T>,
    item: T,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<(), ()> {
    if *shutdown.borrow() {
        return Err(());
    }
    tokio::select! {
        biased;
        _ = shutdown.changed() => Err(()),
        result = sender.send(item) => result.map_err(|_| ()),
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // A supervised host's directory is reclaimed once its process group has ended. For a
        // host started by hand, nothing here proves that no QEMU (a machine's, a build's or
        // one whose cleanup failed) still uses it, so only what is certainly unused goes.
        if self.scratch_owner.is_private() {
            self.scratch_owner.release_unused();
        }
    }
}

/// A TAP the host could not create is the host's setup, not an internal fault.
fn boot_status(message: String, network_unavailable: bool) -> Status {
    if network_unavailable {
        reason::status(
            Code::FailedPrecondition,
            ErrorReason::NetworkUnavailable,
            message,
            &[],
        )
    } else {
        reason::internal(message)
    }
}

fn bridge_for_image() -> Status {
    reason::status(
        Code::FailedPrecondition,
        ErrorReason::UnsupportedForImageMachines,
        "unsupported for image machines: bridge network",
        &[("action", "started with a bridge network")],
    )
}

/// How often the host pings an idle connection, and how long a ping may stay unanswered before
/// the connection, and with it every owner stream on it, is dropped.
pub(super) fn keepalive(grace: Duration) -> (Duration, Duration) {
    (grace / 2, grace / 2)
}

/// How often the host looks for machines without an owner.
pub(super) fn sweep(grace: Duration) -> Duration {
    (grace / 4).min(Duration::from_millis(250))
}

/// The most a machine outlives the loss of its owner: a silent connection is dropped after the
/// keepalive, then the machine has its grace, then the next sweep reclaims it.
fn reclaim_bound(grace: Duration) -> Duration {
    let (interval, timeout) = keepalive(grace);
    interval + timeout + grace + sweep(grace)
}

/// A host without a `system` section answers every call with UNIMPLEMENTED.
#[derive(Clone)]
pub(crate) struct Service {
    inner: Option<Arc<Inner>>,
}

struct ServiceLimits {
    bridges: Vec<String>,
    max_machines: usize,
    grace: Duration,
}

impl Service {
    #[cfg(target_os = "linux")]
    pub(super) fn with_bridges(mut self, bridges: Vec<String>) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.bridges = bridges;
        }
        self
    }

    /// Offer `default_bridge` (one of the approved bridges) and, with `nat`, user-mode NAT;
    /// `tcp_forward` additionally offers a loopback forward on a NAT machine.
    pub(super) fn with_networks(
        mut self,
        default_bridge: Option<String>,
        nat: Nat,
        tcp_forward: bool,
    ) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.default_bridge = default_bridge;
            inner.nat = nat;
            inner.tcp_forward = nat == Nat::Available && tcp_forward;
        }
        self
    }

    /// Create TAP devices with `source` instead of the host's.
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn with_tap_source(mut self, source: nestlet_vmm::tap::TapSource) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.tap_source = source;
        }
        self
    }

    /// Run image machines' processes isolated, with the guest's statistics.
    pub(super) fn with_foreground_guest_statistics(mut self, enabled: bool) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.guest_statistics = enabled;
        }
        self
    }

    /// Serve every local user, each with what is theirs.
    pub(super) fn with_system(mut self, system: bool) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.system = system;
        }
        self
    }

    /// Let one user hold at most `limit` machines.
    pub(super) fn with_user_machine_limit(mut self, limit: Option<usize>) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.max_per_user = limit;
        }
        self
    }

    /// Evict pulled images after a pull that leaves more than `limit` bytes of images.
    #[cfg(target_os = "linux")]
    pub(super) fn with_image_eviction(mut self, prepared: PathBuf, limit: u64) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.eviction = Some((prepared, limit));
        }
        self
    }

    /// Allow pulls from the registries the host's policy names.
    pub(super) fn with_registries(mut self, registries: Registries) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.registries = registries;
        }
        self
    }

    /// Keep detached image machines across a host stop in `store`, and list again the ones an
    /// earlier host kept. Call last: it needs the network policy to be set.
    pub(super) fn with_kept(mut self, store: Arc<MachineStore>) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.kept = Some(store);
        }
        if let Some(inner) = &self.inner {
            inner.adopt_kept();
        }
        self
    }

    /// Serve `BuildImage` with `settings`.
    pub(super) fn with_build(mut self, settings: BuildSettings) -> Self {
        if let Some(inner) = self.inner.as_mut().and_then(Arc::get_mut) {
            inner.build = Some(settings);
        }
        self
    }

    /// Called on a timer by the host.
    pub(crate) fn expire(&self) {
        if let Some(inner) = &self.inner {
            inner.expire();
        }
    }

    /// Refuse new boots and destroy every machine, those in the middle of a start included, by
    /// the paths a destroy and an expiry take. Returns once every machine is destroyed and no
    /// boot is running. Once `abort` is set the host's child processes are killed instead of
    /// waited for, and the result is an error however the machines end up. A machine whose
    /// cleanup keeps failing is retried until `abort`.
    pub(crate) fn shutdown(&self, abort: &AtomicBool) -> Result<(), String> {
        self.inner
            .as_ref()
            .map_or(Ok(()), |inner| inner.shutdown(abort))
    }

    pub(super) fn unconfigured() -> Self {
        Self { inner: None }
    }

    pub(super) fn new(
        runtime: Box<dyn Runtime>,
        store: SystemDiskStore,
        volumes: VolumeStore,
        images: ImageCatalog,
        bridges: Vec<String>,
        max_machines: usize,
        grace: Duration,
    ) -> io::Result<Self> {
        // Snapshots, frozen views and run files only live as long as the host, but they are
        // large and a QEMU may outlive the server, so they go in a directory of this host
        // under the store (see `HostScratch` for who may remove it and when). Other hosts'
        // directories and the flat directories an older host used in the store root are
        // not touched.
        let session = crate::system_disks::runtime_session()?;
        let owner = crate::system_disks::HostScratch::open(store.root(), session.as_deref())?;
        let disk_snapshots = SnapshotStore::open(store.root(), store.database())?;
        Self::new_with_scratch(
            runtime,
            store,
            volumes,
            images,
            disk_snapshots,
            ServiceLimits {
                bridges,
                max_machines,
                grace,
            },
            owner,
            false,
        )
    }

    #[cfg(target_os = "linux")]
    pub(super) fn new_volatile(
        runtime: Box<dyn Runtime>,
        store: SystemDiskStore,
        volumes: VolumeStore,
        images: ImageCatalog,
        disk_snapshots: SnapshotStore,
        max_machines: usize,
        grace: Duration,
    ) -> io::Result<Self> {
        let owner = crate::system_disks::HostScratch::open_volatile(store.root())?;
        Self::new_with_scratch(
            runtime,
            store,
            volumes,
            images,
            disk_snapshots,
            ServiceLimits {
                bridges: Vec::new(),
                max_machines,
                grace,
            },
            owner,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_scratch(
        mut runtime: Box<dyn Runtime>,
        store: SystemDiskStore,
        volumes: VolumeStore,
        images: ImageCatalog,
        disk_snapshots: SnapshotStore,
        limits: ServiceLimits,
        owner: crate::system_disks::HostScratch,
        ephemeral: bool,
    ) -> io::Result<Self> {
        let ServiceLimits {
            bridges,
            max_machines,
            grace,
        } = limits;
        let scratch = owner.dir().to_owned();
        runtime.use_scratch(&scratch);
        sys::create_private_dir_all(&scratch.join("snapshots"))?;
        Ok(Self {
            inner: Some(Arc::new(Inner {
                runtime,
                store,
                volumes: Arc::new(volumes),
                images,
                disk_snapshots,
                scratch,
                scratch_owner: owner,
                registries: Registries::new(&[])?,
                #[cfg(target_os = "linux")]
                eviction: None,
                build: None,
                build_turn: Mutex::new(()),
                pulls: AtomicUsize::new(0),
                pull_turns: Mutex::default(),
                bridges,
                default_bridge: None,
                nat: Nat::Forbidden,
                tcp_forward: false,
                guest_statistics: false,
                #[cfg(target_os = "linux")]
                tap_source: nestlet_vmm::tap::create,
                addresses: Arc::default(),
                max_machines,
                max_per_user: None,
                system: false,
                ephemeral,
                grace,
                registry: Mutex::default(),
                kept: None,
                gate: Mutex::default(),
                stream_shutdown: tokio::sync::watch::channel(false).0,
            })),
        })
    }

    fn inner(&self) -> Result<Arc<Inner>, Status> {
        self.inner
            .clone()
            .ok_or_else(|| reason::unimplemented("this host has no system disk support"))
    }

    /// [`Self::inner`] for a request of `feature`, before anything is created for it.
    fn offering(&self, capability: &str, feature: &str) -> Result<Arc<Inner>, Status> {
        let inner = self.inner()?;
        inner.offers(capability, feature)?;
        Ok(inner)
    }
}

pub(crate) fn status_of(error: io::Error) -> Status {
    use io::ErrorKind::*;
    let code = match error.kind() {
        NotFound => Code::NotFound,
        InvalidInput => Code::InvalidArgument,
        AlreadyExists => Code::AlreadyExists,
        TimedOut => Code::DeadlineExceeded,
        PermissionDenied => Code::PermissionDenied,
        Interrupted => Code::Cancelled,
        WouldBlock | InvalidData | ResourceBusy | Unsupported => Code::FailedPrecondition,
        StorageFull | QuotaExceeded | FileTooLarge => Code::ResourceExhausted,
        ConnectionAborted | BrokenPipe => Code::Unavailable,
        _ => Code::Internal,
    };
    reason::from_io(code, &error)
}

/// Twelve random hexadecimal characters, short enough to type.
fn new_id() -> io::Result<String> {
    let mut bytes = [0u8; 6];
    sys::random(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// A bounded duration from a request field where zero selects `default`.
fn bounded(ms: u32, default: Duration, max: Duration, what: &str) -> Result<Duration, Status> {
    let value = if ms == 0 {
        default
    } else {
        Duration::from_millis(ms.into())
    };
    if value > max {
        return Err(reason::invalid_argument(format!(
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

/// A wire instant from milliseconds since the Unix epoch.
fn timestamp(unix_ms: i64) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: unix_ms.div_euclid(1000),
        nanos: unix_ms.rem_euclid(1000) as i32 * 1_000_000,
    }
}

fn volume(manifest: &crate::VolumeManifest, mounted: bool) -> wire::Volume {
    wire::Volume {
        name: manifest.name.clone(),
        path: manifest.path.clone(),
        mounted,
        id: manifest.id.clone(),
    }
}

fn disk(store: &SystemDiskStore, id: &str) -> io::Result<wire::Disk> {
    Ok(wire::Disk {
        disk_id: id.to_owned(),
        parent_id: store.manifest(id)?.parent.unwrap_or_default(),
        digest: chain_digest(store, id)?,
    })
}

/// Send the machine's network plan to the guest and wait for its confirmation. A guest agent
/// too old for LAN networking is refused, except under NAT, whose address it has always
/// obtained on its own: there nothing is awaited and the status stays UNKNOWN.
fn bring_up(slot: &Slot, instance: &dyn Instance, timeout: Duration) -> Result<(), Status> {
    let Some(lan) = &slot.lan else {
        return Ok(());
    };
    let link = match instance.lan() {
        Ok(link) => link,
        Err(error)
            if lan.plan.mode == network::Mode::Nat
                && error.kind() == io::ErrorKind::Unsupported =>
        {
            slot.net.lock().unwrap().unobservable(error.to_string());
            return Ok(());
        }
        Err(error) => return Err(reason::failed_precondition(error.to_string())),
    };
    let seen = network::settle(&*link, &lan.plan, timeout)?;
    slot.net.lock().unwrap().attach(link, Some(seen));
    Ok(())
}

/// `instance` once its network is up; a machine whose network cannot be confirmed is
/// stopped, keeping it only when that cannot be confirmed.
fn settled(
    slot: &Slot,
    instance: Box<dyn Instance>,
    timeout: Duration,
) -> Result<Box<dyn Instance>, Failed> {
    match bring_up(slot, &*instance, timeout) {
        Ok(()) => Ok(instance),
        Err(status) => Err(abandon(instance, status)),
    }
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

impl From<BootFailure> for Failed {
    fn from(failure: BootFailure) -> Self {
        Self {
            status: boot_status(failure.message, failure.network_unavailable),
            retained: failure.retained,
        }
    }
}

/// Stop a machine that is of no use any more, keeping it when it cannot be stopped.
fn abandon(mut instance: Box<dyn Instance>, status: Status) -> Failed {
    match instance.stop() {
        Ok(()) => status.into(),
        Err(error) => Failed {
            status: reason::amend(
                &status,
                &format!("cleanup failed: {error}"),
                "cleanup",
                "failed",
            ),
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
            &NEVER,
        )
        .map_err(status_of)?;
    match run.status {
        ExitStatus::Code(0) => Ok(()),
        status => Err(reason::internal(format!(
            "`{}` in the guest failed: {status:?}",
            argv.join(" ")
        ))),
    }
}

/// The live machine a fork names by ID or by name; a string that is both is ambiguous.
fn resolve(registry: &Registry, source: &str, caller: Caller) -> Result<Arc<Slot>, Status> {
    // A destroyed machine's ID is stale: its name may belong to another machine by now.
    let by_id = registry
        .machines
        .get(source)
        .filter(|slot| slot.uid == caller.0 && slot.state() != MachineState::Destroyed);
    let by_name = registry.machines.values().find(|slot| {
        slot.uid == caller.0 && slot.name == source && slot.state() != MachineState::Destroyed
    });
    match (by_id, by_name) {
        (Some(id), Some(name)) if id.id != name.id => Err(reason::invalid_argument(
            "source is the ID of one machine and the name of another",
        )),
        (Some(slot), _) | (None, Some(slot)) => Ok(slot.clone()),
        (None, None) => Err(reason::not_found("unknown machine")),
    }
}

/// The outcome of a request that was seen before, once its first run has finished.
fn replayed(original: &Slot) -> Result<wire::Machine, Status> {
    drop(original.resources.lock().unwrap());
    match original.state() {
        MachineState::Unspecified => {
            Err(reason::aborted("the original start of this request failed"))
        }
        _ => Ok(original.machine()),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Status> + Send + 'static,
) -> Result<Response<T>, Status> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| reason::internal("machine task failed"))?
        .map(Response::new)
}

impl Inner {
    /// The machine `caller` created; another user's is as unknown as one that never existed.
    fn slot(&self, id: &str, caller: Caller) -> Result<Arc<Slot>, Status> {
        self.registry
            .lock()
            .unwrap()
            .machines
            .get(id)
            .filter(|slot| slot.uid == caller.0)
            .cloned()
            .ok_or_else(|| reason::not_found("unknown machine"))
    }

    /// Who a call changes the image catalog as: a user host has one user and no rules, a system
    /// host gives every user what is theirs.
    fn actor(&self, caller: Caller) -> crate::Actor {
        if self.system {
            crate::Actor::User(caller.0)
        } else {
            crate::Actor::Unrestricted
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
                return Err(reason::already_exists(
                    "request_id was used with different input",
                ));
            }
            return registry.machines.get(id).cloned().map(Some).ok_or_else(|| {
                reason::failed_precondition("the machine of this request is not retained")
            });
        }
        let (mut live, mut mine) = (0, 0);
        for other in registry.machines.values() {
            if other.state() != MachineState::Destroyed {
                live += 1;
                if other.uid == slot.uid {
                    mine += 1;
                    if !slot.name.is_empty() && other.name == slot.name {
                        return Err(reason::already_exists("machine name is in use"));
                    }
                }
            }
        }
        if live >= self.max_machines {
            return Err(reason::resource_exhausted("machine capacity exhausted"));
        }
        if self.max_per_user.is_some_and(|limit| mine >= limit) {
            return Err(reason::resource_exhausted(
                "your machine limit is reached: delete one first",
            ));
        }
        // IDs are short enough to repeat; replacing the entry would lose a machine.
        if registry.machines.contains_key(&slot.id) {
            return Err(reason::aborted("machine ID collision: try again"));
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

    /// The recorded outcome of a Seal or Restart seen before, or ALREADY_EXISTS when the
    /// request_id came with different input. Call with the machine locked, so a concurrent
    /// retry waits for the first run instead of repeating it.
    fn recorded(
        &self,
        caller: Caller,
        request_id: &str,
        fingerprint: &str,
    ) -> Result<Option<Outcome>, Status> {
        if request_id.is_empty() || request_id.len() > 128 {
            return Err(reason::invalid_argument("request_id must be 1-128 bytes"));
        }
        match self
            .registry
            .lock()
            .unwrap()
            .outcomes
            .get(&scoped(caller, request_id))
        {
            Some((previous, _)) if previous != fingerprint => Err(reason::already_exists(
                "request_id was used with different input",
            )),
            Some((_, outcome)) => Ok(Some(outcome.clone())),
            None => Ok(None),
        }
    }

    /// Remember a successful outcome, within the same bound as creations.
    fn record(&self, caller: Caller, request_id: &str, fingerprint: String, outcome: Outcome) {
        let request_id = scoped(caller, request_id);
        let mut registry = self.registry.lock().unwrap();
        registry
            .outcomes
            .insert(request_id.clone(), (fingerprint, outcome));
        registry.outcome_order.push_back(request_id);
        if registry.outcome_order.len() > RETAINED {
            let oldest = registry.outcome_order.pop_front().unwrap();
            registry.outcomes.remove(&oldest);
        }
    }

    /// Release the reservation of a machine that never came up.
    fn discard(&self, slot: &Slot, request_id: &str) {
        let mut registry = self.registry.lock().unwrap();
        registry.machines.remove(&slot.id);
        registry.replays.remove(request_id);
        registry.replay_order.retain(|id| id != request_id);
    }

    /// Refuse `feature` (a plural) on a host whose system does not have it.
    fn offers(&self, capability: &str, feature: &str) -> Result<(), Status> {
        let copies = matches!(capability, "disk_snapshots" | "live_disk_capture");
        let Some(system) = self.runtime.limited() else {
            return Ok(());
        };
        if copies && self.runtime.live_disk_capture() {
            return Ok(());
        }
        Err(reason::status(
            Code::FailedPrecondition,
            ErrorReason::UnsupportedCapability,
            format!("{feature} are not available on {system}"),
            &[("capability", capability)],
        ))
    }

    fn start(
        self: &Arc<Self>,
        caller: Caller,
        request: wire::CreateMachineRequest,
    ) -> Result<wire::Machine, Status> {
        if request.request_id.is_empty() || request.request_id.len() > 128 {
            return Err(reason::invalid_argument("request_id must be 1-128 bytes"));
        }
        if request.name.len() > 128 || request.name.chars().any(char::is_control) {
            return Err(reason::invalid_argument("invalid machine name"));
        }
        let given: Vec<&str> = [
            (!request.disk_id.is_empty(), "disk_id"),
            (request.image.is_some(), "image"),
            (!request.snapshot.is_empty(), "snapshot"),
        ]
        .into_iter()
        .filter_map(|(given, field)| given.then_some(field))
        .collect();
        let sources =
            "exactly one of disk_id, image (a catalog reference) and snapshot is required";
        if given.is_empty() {
            return Err(reason::invalid_argument(sources));
        }
        if given.len() > 1 {
            return Err(reason::status(
                Code::InvalidArgument,
                ErrorReason::InvalidArgument,
                format!("{sources}, not {}", given.join(" and ")),
                &[("fields", &given.join(","))],
            ));
        }
        for (asked, capability, feature) in [
            (!request.disk_id.is_empty(), "system_disks", "system disks"),
            (!request.snapshot.is_empty(), "disk_snapshots", "snapshots"),
            (request.network.is_some(), "bridge_network", "bridges"),
            (!request.mounts.is_empty(), "volumes", "shared directories"),
        ] {
            if asked {
                self.offers(capability, feature)?;
            }
        }
        // A request seen before returns its machine even if the tag, the disk, the snapshot or
        // the volume it named has changed or gone since: the replay pins what the first run
        // resolved.
        let fingerprint = format!("start {request:?}");
        let key = scoped(caller, &request.request_id);
        let seen = self.registry.lock().unwrap().replays.get(&key).cloned();
        if let Some((previous, id)) = seen {
            if previous != fingerprint {
                return Err(reason::already_exists(
                    "request_id was used with different input",
                ));
            }
            let original = self.slot(&id, caller)?;
            return replayed(&original);
        }
        let snapshot = if request.snapshot.is_empty() {
            None
        } else {
            Some(self.disk_snapshot_to_start(caller, &request.snapshot, &request.snapshot_id)?)
        };
        let ownership = self.ownership(request.ownership_mode)?;
        let imaged = request.image.is_some()
            || snapshot
                .as_ref()
                .is_some_and(|snapshot| !snapshot.image_digest.is_empty());
        if imaged && request.network.is_some() {
            return Err(bridge_for_image());
        }
        let forward = self.forward_request(&request)?;
        let image = match &request.image {
            Some(image) => Some(self.image_reference(Some(image.clone()))?),
            None => None,
        };
        // Absent selects the documented default; an explicit zero reaches validate and is rejected.
        let (cpus, memory_mib) = snapshot
            .as_ref()
            .map_or((1, 512), |snapshot| (snapshot.cpus, snapshot.memory_mib));
        let resources = MachineResources {
            cpus: request.cpus.unwrap_or(cpus),
            memory_mib: request.memory_mib.unwrap_or(memory_mib),
        };
        resources.validate().map_err(status_of)?;
        let timeout = bounded(
            request.start_timeout_ms,
            DEFAULT_START,
            MAX_START,
            "start_timeout_ms",
        )?;
        let settle = bounded(
            request.network_timeout_ms,
            DEFAULT_NETWORK,
            MAX_START,
            "network_timeout_ms",
        )?;
        let mut planned = self.network(request.network.as_ref(), request.nat.as_ref())?;
        if imaged {
            // An image guest configures its own user-mode network, as a workspace's does.
            planned.lan = None;
        }
        check_mount_paths(request.mounts.iter().map(|mount| mount.path.as_str()))
            .map_err(status_of)?;
        let mounts = normalize_mounts(&request.mounts)?;
        if !mounts.is_empty() {
            self.runtime.directories().map_err(status_of)?;
        }
        let mut names: Vec<&str> = request.mounts.iter().map(|m| m.volume.as_str()).collect();
        names.sort_unstable();
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(reason::invalid_argument("a volume is mounted twice"));
        }
        // The pin fixes the digest the machine runs, even if a tag moves meanwhile.
        let image_reference = image.clone().unwrap_or_default();
        let pin = match image {
            Some(reference) => {
                // A missing image is pulled here, after every check the request can fail and a
                // replay can return; this thread is a blocking one, so it may wait on the pull.
                let pin =
                    tokio::runtime::Handle::current().block_on(self.ensure_image(&reference))?;
                Some(pin)
            }
            None => None,
        };
        let running = match &snapshot {
            Some(snapshot) => (
                snapshot.image_digest.clone(),
                snapshot.image_reference.clone(),
            ),
            None => (
                pin.as_ref()
                    .map(|pin| pin.digest().to_owned())
                    .unwrap_or_default(),
                image_reference,
            ),
        };
        let slot = Slot::new(
            caller.0,
            request.name.clone(),
            request.disk_id.clone(),
            running,
            Some(&planned),
            resources,
            snapshot.is_some(),
            self.grace,
        )
        .map_err(status_of)?;
        slot.own(ownership, self.grace);
        // Held from reservation to the end of the boot, so a replay waits for the outcome.
        let mut owned = slot.resources.lock().unwrap();
        let admitted = self.admit(&mut self.registry.lock().unwrap(), &slot, &key, fingerprint)?;
        if let Some(original) = admitted {
            drop(owned);
            return replayed(&original);
        }
        let discard = || self.discard(&slot, &key);
        // Held until the machine has stopped; any failure below drops it with this frame.
        let address = match self.reserve(planned.address) {
            Ok(address) => address,
            Err(status) => {
                discard();
                return Err(status);
            }
        };
        // The machine's own names for the files, so that deleting the snapshot leaves it alone.
        let base = match &snapshot {
            Some(snapshot) => {
                let dir = self.scratch.join(format!("disk-{}", slot.id));
                match self.disk_snapshots.check_out(snapshot, dir) {
                    Ok(files) => Some(Arc::new(files)),
                    Err(error) => {
                        discard();
                        return Err(status_of(error));
                    }
                }
            }
            None => None,
        };
        // Needed only to commit the machine or to run the image's default command. The image may
        // be gone, and the machine starts without it.
        let pin = pin.or_else(|| {
            let digest = &snapshot.as_ref()?.image_digest;
            self.images.pin(digest).ok()
        });
        let lease = if request.disk_id.is_empty() {
            None
        } else {
            match self
                .store
                .visible_to(&request.disk_id, caller.0)
                .and_then(|()| self.store.lease(&request.disk_id))
            {
                Ok(lease) => Some(lease),
                Err(error) => {
                    discard();
                    return Err(status_of(error));
                }
            }
        };
        // All or nothing: a lease that fails drops the ones already taken.
        let mut sources = Vec::with_capacity(mounts.len());
        for mount in &mounts {
            match self
                .volumes
                .lease(caller.0, &mount.volume, &mount.volume_id)
            {
                Ok(volume) => sources.push(MountSource::Volume(Arc::new(volume))),
                Err(error) => {
                    discard();
                    return Err(status_of(error));
                }
            }
        }
        let directories = directories_of(caller.0, &mounts, &sources);
        // The port is only chosen here: the listener closes before the VM binds it, so another
        // process can take it meanwhile. The VM then fails to start and no endpoint is
        // reported; the reservation is not atomic.
        let endpoint = match forward {
            Some(guest_port) => match loopback_port() {
                Ok(port) => {
                    planned.config.as_mut().unwrap().forwards = vec![TcpForward {
                        host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
                        guest: SocketAddrV4::new(NAT_GUEST, guest_port),
                    }];
                    Some(wire::TcpEndpoint {
                        address: Ipv4Addr::LOCALHOST.to_string(),
                        port: port.into(),
                        guest_tcp_port: guest_port.into(),
                    })
                }
                Err(error) => {
                    discard();
                    return Err(reason::internal(format!(
                        "allocate a loopback port: {error}"
                    )));
                }
            },
            None => None,
        };
        // A detached image machine is registered before it boots, with its disks in a directory
        // of its own, so that it survives the host being stopped.
        let record = match self
            .kept
            .as_ref()
            .filter(|_| imaged && slot.detached.load(Ordering::Relaxed))
        {
            Some(store) => match store.create(
                &slot.id,
                caller.0,
                &slot.name,
                // What a snapshot decided is part of the machine from here on.
                wire::CreateMachineRequest {
                    cpus: Some(resources.cpus),
                    memory_mib: Some(resources.memory_mib),
                    ..request.clone()
                }
                .encode_to_vec(),
                &slot.image_reference,
                &slot.image_digest,
            ) {
                Ok(record) => Some(record),
                Err(error) => {
                    discard();
                    return Err(status_of(error));
                }
            },
            None => None,
        };
        let forget = |record: &Option<KeptMachine>| {
            if let Some(Err(error)) = record.as_ref().map(KeptMachine::remove) {
                eprintln!("nestletd: machine {}: {error}", slot.id);
            }
        };
        let _faults = slot.faults.scope();
        let disk = base.as_ref().map(|files| files.disk());
        let source = match (&disk, &pin) {
            (Some(disk), _) => Some(ImageSource::Disk(disk)),
            (None, Some(pin)) => Some(ImageSource::Layout(pin.layout())),
            (None, None) => None,
        };
        let booted = match (source, &disk, &lease) {
            (Some(source), ..) if imaged => self
                .runtime
                .boot_image(
                    source,
                    resources,
                    planned.config,
                    &directories,
                    record.as_ref().map(KeptMachine::dir),
                    timeout,
                )
                .map_err(Failed::from),
            (_, Some(disk), _) => self
                .runtime
                .boot_system(disk, resources, None, &[], &[], timeout)
                .map_err(Failed::from)
                .and_then(|first| {
                    self.reidentify(first, resources, planned.config, &directories, timeout)
                }),
            (_, None, Some(lease)) => self
                .runtime
                .boot_system(
                    lease.path(),
                    resources,
                    planned.config,
                    &[],
                    &directories,
                    timeout,
                )
                .map_err(Failed::from),
            (_, None, None) => unreachable!("a start has an image, a disk or a snapshot"),
        }
        .and_then(|instance| settled(&slot, instance, settle));
        match booted {
            Ok(instance) => {
                if let Some(record) = &record
                    && let Err(error) = record.publish()
                {
                    eprintln!("nestletd: machine {}: {error}", slot.id);
                }
                *owned = Resources {
                    instance: Some(instance),
                    mounts: sources,
                    address,
                    _lease: lease,
                    // A kept machine has its own copy of its disks.
                    _image: pin.filter(|_| record.is_none()),
                    base: base.filter(|_| record.is_none()),
                };
                *slot.kept.lock().unwrap() = record;
                *slot.mounts.lock().unwrap() = mounts;
                *slot.forward.lock().unwrap() = endpoint;
                slot.set(MachineState::Running, String::new());
                slot.lease.begin(Instant::now());
                Slot::watch(&slot);
                Ok(slot.machine())
            }
            Err(Failed {
                status,
                retained: None,
            }) => {
                forget(&record);
                discard();
                Err(status)
            }
            Err(Failed {
                status,
                retained: Some(instance),
            }) => {
                *owned = Resources {
                    instance: Some(instance),
                    mounts: sources,
                    address,
                    _lease: lease,
                    _image: pin,
                    base,
                };
                *slot.kept.lock().unwrap() = record;
                let message = status.message().to_owned();
                slot.set(MachineState::CleanupFailed, message.clone());
                Err(reason::internal(format!(
                    "{message}; machine {} keeps its resources until it is destroyed",
                    slot.id
                )))
            }
        }
    }

    /// The ownership a request asks for, when this host has it.
    fn ownership(&self, mode: i32) -> Result<wire::OwnershipMode, Status> {
        let ownership = wire::OwnershipMode::try_from(mode)
            .map_err(|_| reason::invalid_argument("unknown ownership_mode"))?;
        if self.ephemeral && ownership == wire::OwnershipMode::Detached {
            return Err(reason::invalid_argument(
                "detached machines are not available in an ephemeral runtime",
            ));
        }
        Ok(ownership)
    }

    fn fork(
        &self,
        caller: Caller,
        request: wire::ForkMachineRequest,
    ) -> Result<wire::Machine, Status> {
        if request.request_id.is_empty() || request.request_id.len() > 128 {
            return Err(reason::invalid_argument("request_id must be 1-128 bytes"));
        }
        if request.name.len() > 128 || request.name.chars().any(char::is_control) {
            return Err(reason::invalid_argument("invalid machine name"));
        }
        if request.source.is_empty() {
            return Err(reason::invalid_argument("source is required"));
        }
        let timeout = bounded(
            request.start_timeout_ms,
            DEFAULT_START,
            MAX_START,
            "start_timeout_ms",
        )?;
        let ownership = self.ownership(request.ownership_mode)?;
        let mut planned = self.network(request.network.as_ref(), request.nat.as_ref())?;
        let mut registry = self.registry.lock().unwrap();
        let source = resolve(&registry, &request.source, caller)?;
        let imaged = !source.image_digest.is_empty();
        if imaged {
            if request.network.is_some() {
                return Err(bridge_for_image());
            }
            // An image guest configures its own user-mode network.
            planned.lan = None;
        }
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
            caller.0,
            request.name.clone(),
            source.disk_id.clone(),
            (source.image_digest.clone(), source.image_reference.clone()),
            Some(&planned),
            shape,
            true,
            self.grace,
        )
        .map_err(status_of)?;
        slot.own(ownership, self.grace);
        // Held from reservation to the end of the boots, so a replay waits for the outcome.
        let mut owned = slot.resources.lock().unwrap();
        // The source is part of the input by identity, so a name that moved is a new request.
        let fingerprint = format!(
            "fork {} {:?}",
            source.id,
            wire::ForkMachineRequest {
                source: String::new(),
                ..request.clone()
            }
        );
        let key = scoped(caller, &request.request_id);
        let admitted = self.admit(&mut registry, &slot, &key, fingerprint)?;
        drop(registry);
        if let Some(original) = admitted {
            drop(owned);
            return replayed(&original);
        }
        let discard = || self.discard(&slot, &key);
        let address = match self.reserve(planned.address) {
            Ok(address) => address,
            Err(status) => {
                discard();
                return Err(status);
            }
        };
        // The child's chain runs through the source's base disk.
        let lease = match self.base_lease(&source.disk_id) {
            Ok(lease) => lease,
            Err(status) => {
                discard();
                return Err(status);
            }
        };
        let pin = imaged
            .then(|| self.images.pin(&source.image_digest).ok())
            .flatten();
        // What the child mounts is held from here on, whatever becomes of the boot.
        let mut mounted = Mounted::default();
        let mut base = None;
        let _faults = slot.faults.scope();
        let forked = self
            .fork_child(
                &slot,
                &source,
                planned.config,
                request.volume_mode,
                &mut mounted,
                &mut base,
                timeout,
            )
            .and_then(|instance| settled(&slot, instance, DEFAULT_NETWORK));
        match forked {
            Ok(instance) => {
                *owned = Resources {
                    instance: Some(instance),
                    mounts: mounted.sources,
                    address,
                    _lease: lease,
                    _image: pin,
                    base,
                };
                *slot.mounts.lock().unwrap() = mounted.mounts;
                slot.set(MachineState::Running, String::new());
                slot.lease.begin(Instant::now());
                Slot::watch(&slot);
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
                    mounts: mounted.sources,
                    address,
                    _lease: lease,
                    _image: pin,
                    base,
                };
                slot.set(MachineState::CleanupFailed, status.message().to_owned());
                Err(reason::internal(format!(
                    "{}; machine {} keeps its resources until it is destroyed",
                    status.message(),
                    slot.id
                )))
            }
        }
    }

    /// Hold the sealed disk that a machine's disk continues from, when there is one.
    fn base_lease(&self, disk_id: &str) -> Result<Option<DiskLease>, Status> {
        (!disk_id.is_empty())
            .then(|| self.store.lease(disk_id))
            .transpose()
            .map_err(status_of)
    }

    /// Freeze or copy the source's disk, then boot `child` from it. The source is locked only
    /// until then. `base` receives what the child's disk continues from.
    #[allow(clippy::too_many_arguments)]
    fn fork_child(
        &self,
        child: &Slot,
        source: &Slot,
        network: Option<NetworkConfig>,
        volume_mode: i32,
        mounted: &mut Mounted,
        base: &mut Option<Arc<DiskFiles>>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, Failed> {
        let (caller, shape) = (child.uid, child.shape);
        let view = {
            let mut owned = source.resources.lock().unwrap();
            source.reconcile(&mut owned)?;
            if source
                .lan
                .as_ref()
                .is_some_and(|lan| lan.plan.mode != network::Mode::Nat)
            {
                return Err(reason::failed_precondition(
                    "a machine attached to a bridge cannot be forked",
                )
                .into());
            }
            if !self.runtime.live_disk_capture() {
                return Err(reason::failed_precondition(
                    "live disk capture is unavailable on this host",
                )
                .into());
            }
            let instance = owned
                .instance
                .as_mut()
                .expect("a running machine has its instance");
            if source.image_digest.is_empty() {
                guest_succeeds(&**instance, &["sync"])?;
            }
            // Before anything is frozen: a missing mode or a failed copy ends the fork here.
            let source_mounts = source.mounts.lock().unwrap().clone();
            *mounted = self.derive_mounts(caller, &source_mounts, &owned.mounts, volume_mode)?;
            *base = owned.base.clone();
            let instance = owned
                .instance
                .as_mut()
                .expect("a running machine has its instance");
            if source.image_digest.is_empty() {
                let view = instance.capture(timeout).map_err(status_of)?;
                source.frozen.store(true, Ordering::SeqCst);
                Some(view)
            } else {
                let dir = self.scratch.join(format!("disk-{}", child.id));
                let files = DiskFiles::create(dir).map_err(status_of)?;
                instance
                    .export_image_disk(files.dir(), timeout)
                    .map_err(status_of)?;
                *base = Some(Arc::new(files));
                None
            }
        };
        let directories = directories_of(caller, &mounted.mounts, &mounted.sources);
        let Some(view) = view else {
            let files = base.as_ref().expect("an image disk was exported");
            self.runtime
                .settle_image_disk(files.dir(), timeout)
                .map_err(status_of)?;
            let disk = files.disk();
            let source = ImageSource::Disk(&disk);
            return self
                .runtime
                .boot_image(source, shape, network, &directories, None, timeout)
                .map_err(Failed::from);
        };
        let first = self
            .runtime
            .boot_view(view, shape, None, &directories, timeout)?;
        self.reidentify(first, shape, network, &directories, timeout)
    }

    /// Give a machine that continues from another's system disk an identity of its own: reset
    /// it in `first`, a boot without a network, and boot the resulting disk for real.
    fn reidentify(
        &self,
        mut first: Box<dyn Instance>,
        shape: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, Failed> {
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
            .boot_view(reset, shape, network, directories, timeout)
            .map_err(Failed::from)
    }

    fn exec(
        &self,
        caller: Caller,
        request: wire::ExecMachineCommandRequest,
        cancel: &AtomicBool,
    ) -> Result<wire::ExecMachineCommandResponse, Status> {
        let argv = match (request.argv.is_empty(), request.shell.is_empty()) {
            (false, true) if !request.argv[0].is_empty() => request.argv,
            (true, false) => vec!["/bin/sh".into(), "-c".into(), request.shell],
            _ => {
                return Err(reason::invalid_argument(
                    "exactly one of a non-empty argv and shell is required",
                ));
            }
        };
        let timeout = bounded(request.timeout_ms, DEFAULT_EXEC, MAX_EXEC, "timeout_ms")?;
        let max_output = match request.max_output_bytes as usize {
            0 => DEFAULT_OUTPUT,
            n if n > MAX_OUTPUT => {
                return Err(reason::invalid_argument(format!(
                    "max_output_bytes exceeds {MAX_OUTPUT}"
                )));
            }
            n => n,
        };
        let slot = self.slot(&request.machine_id, caller)?;
        let mut owned = slot.resources.lock().unwrap();
        slot.reconcile(&mut owned)?;
        let instance = owned
            .instance
            .as_mut()
            .expect("a running machine has its instance");
        let run = match instance.exec(argv, timeout, max_output, cancel) {
            Ok(run) => run,
            Err(error) => {
                // A guest that died during the command is stopped, not a host fault. Its
                // control connection drops a moment before the VM process is reaped.
                let mut exited = instance.exited();
                let grace = Instant::now() + EXIT_GRACE;
                while !exited
                    && !matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::InvalidInput
                            | io::ErrorKind::Interrupted
                    )
                    && Instant::now() < grace
                {
                    std::thread::sleep(Duration::from_millis(100));
                    exited = instance.exited();
                }
                if exited {
                    slot.release_stopped(&mut owned);
                    slot.set(MachineState::Stopped, String::new());
                    return Err(reason::failed_precondition("the guest exited"));
                }
                return Err(status_of(error));
            }
        };
        Ok(wire::ExecMachineCommandResponse {
            outcome: Some(match run.status {
                ExitStatus::Code(code) => wire::exec_machine_command_response::Outcome::Code(code),
                ExitStatus::Signal(signal) => {
                    wire::exec_machine_command_response::Outcome::Signal(signal)
                }
            }),
            stdout: run.stdout.bytes,
            stderr: run.stderr.bytes,
            stdout_truncated: run.stdout.truncated,
            stderr_truncated: run.stderr.truncated,
        })
    }

    fn stop(&self, caller: Caller, id: &str) -> Result<wire::Machine, Status> {
        let slot = self.slot(id, caller)?;
        let mut owned = slot.resources.lock().unwrap();
        match slot.state() {
            MachineState::Stopped => {}
            MachineState::Running => {
                let instance = owned
                    .instance
                    .as_mut()
                    .expect("a running machine has its instance");
                // One that already exited on its own has nothing left to shut down, and took its
                // processes with it; otherwise they end, and are seen to, before the guest does.
                let gone = instance.exited();
                slot.close_processes(gone)?;
                if !gone {
                    instance.shutdown(STOP_TIMEOUT).map_err(status_of)?;
                }
                // The VM has exited, so the volumes are no longer written and the TAP is gone.
                slot.release_stopped(&mut owned);
                slot.set(MachineState::Stopped, String::new());
            }
            state => {
                return Err(reason::failed_precondition(format!(
                    "machine is {}",
                    state.as_str_name()
                )));
            }
        }
        Ok(slot.machine())
    }

    fn seal(
        &self,
        caller: Caller,
        request: wire::SealMachineRequest,
    ) -> Result<wire::Disk, Status> {
        crate::system_disks::valid_name(&request.disk_id).map_err(status_of)?;
        let timeout = bounded(request.timeout_ms, DEFAULT_SEAL, MAX_SEAL, "timeout_ms")?;
        let fingerprint = format!(
            "seal\0{}\0{}\0{}",
            request.machine_id, request.disk_id, request.timeout_ms
        );
        let slot = self.slot(&request.machine_id, caller)?;
        let mut owned = slot.resources.lock().unwrap();
        if let Some(Outcome::Disk(done)) =
            self.recorded(caller, &request.request_id, &fingerprint)?
        {
            return Ok(done);
        }
        slot.reconcile(&mut owned)?;
        slot.require_system_disk("sealed")?;
        if slot.frozen.load(Ordering::SeqCst) {
            return Err(reason::failed_precondition(
                "a machine that was forked from, or is a fork, cannot be sealed",
            ));
        }
        if self.store.manifest(&request.disk_id).is_ok() {
            return Err(reason::already_exists("disk already exists"));
        }
        slot.close_processes(false)?;
        let instance = owned
            .instance
            .as_mut()
            .expect("a running machine has its instance");
        let sealed = instance.seal(&self.store, &request.disk_id, &slot.disk_id, timeout);
        // A seal that fails before power off leaves the guest running; otherwise it is stopped.
        if sealed.is_ok() || !instance.running() {
            slot.release_stopped(&mut owned);
            slot.set(MachineState::Stopped, String::new());
        } else {
            slot.procs.reopen();
        }
        let manifest = sealed.map_err(status_of)?;
        self.store
            .set_owner(&manifest.id, caller.0)
            .map_err(status_of)?;
        let done = disk(&self.store, &manifest.id).map_err(status_of)?;
        self.record(
            caller,
            &request.request_id,
            fingerprint,
            Outcome::Disk(done.clone()),
        );
        Ok(done)
    }

    fn restart(
        &self,
        caller: Caller,
        request: wire::RestartMachineRequest,
    ) -> Result<wire::Machine, Status> {
        let timeout = bounded(
            request.start_timeout_ms,
            DEFAULT_START,
            MAX_START,
            "start_timeout_ms",
        )?;
        let fingerprint = format!(
            "restart\0{}\0{}",
            request.machine_id, request.start_timeout_ms
        );
        let slot = self.slot(&request.machine_id, caller)?;
        let mut owned = slot.resources.lock().unwrap();
        if let Some(Outcome::Machine(done)) =
            self.recorded(caller, &request.request_id, &fingerprint)?
        {
            // The network is what the guest says now, not what it said then.
            return Ok(wire::Machine {
                network: slot.machine().network,
                ..*done
            });
        }
        slot.require(MachineState::Stopped)?;
        let instance = owned
            .instance
            .as_mut()
            .expect("a stopped machine keeps its instance");
        if !instance.restartable() {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::RestartUnsupported,
                "a machine that had a volume cannot restart",
                &[],
            ));
        }
        // Processes of the run that ended are gone before the next one can start; its VM is.
        slot.close_processes(true)?;
        // The address was released when the machine stopped; another may hold it now.
        let address = self.reserve(slot.lan.as_ref().and_then(|lan| lan.address.clone()))?;
        slot.mark_clean(false);
        let restarted = instance.restart(timeout).map_err(status_of);
        // A network that does not come up ends the new VM again, leaving the disks.
        let restarted = restarted.and_then(|()| {
            bring_up(&slot, &**instance, DEFAULT_NETWORK).inspect_err(|_| {
                if instance.shutdown(STOP_TIMEOUT).is_err() {
                    slot.net.lock().unwrap().detach();
                }
            })
        });
        match restarted {
            Ok(()) => {
                owned.address = address;
                slot.set(MachineState::Running, String::new());
                slot.procs.reopen();
                let done = slot.machine();
                self.record(
                    caller,
                    &request.request_id,
                    fingerprint,
                    Outcome::Machine(Box::new(done.clone())),
                );
                Ok(done)
            }
            Err(status) => {
                // The disks are retained unless the new VM could not be terminated.
                if instance.running() {
                    owned.address = address;
                    slot.set(MachineState::CleanupFailed, status.message().to_owned());
                } else {
                    slot.mark_clean(true);
                }
                Err(status)
            }
        }
    }

    fn destroy(&self, caller: Caller, id: &str) -> Result<wire::Machine, Status> {
        let slot = self.slot(id, caller)?;
        // Seen before the machine's lock is waited for, so a renewal cannot outlast a release.
        slot.lease.end(Instant::now());
        let mut owned = slot.resources.lock().unwrap();
        Ok(self.destroy_locked(&slot, &mut owned))
    }

    /// Reclaim every machine without an owner stream past its grace, running or stopped. A
    /// machine in the middle of an operation is skipped, and one whose cleanup failed is tried
    /// again after another grace.
    fn expire(&self) {
        let now = Instant::now();
        let lapsed: Vec<_> = self
            .registry
            .lock()
            .unwrap()
            .machines
            .values()
            .filter(|slot| slot.unowned_since(now) || slot.lease.due(now))
            .cloned()
            .collect();
        for slot in lapsed {
            if matches!(
                slot.state(),
                MachineState::Unspecified | MachineState::Destroyed
            ) {
                continue;
            }
            if let Ok(mut owned) = slot.resources.try_lock() {
                self.destroy_locked(&slot, &mut owned);
            }
        }
    }

    fn destroy_locked(&self, slot: &Slot, owned: &mut Resources) -> wire::Machine {
        if slot.state() == MachineState::Destroyed {
            return slot.machine();
        }
        slot.lease.end(Instant::now());
        // Streams that do not end are a failure. Processes the guest could not confirm ended
        // are settled by ending the VM, which is what a destroy does next.
        if let Err(error) = slot.faults.cleanup(faults::Step::Processes) {
            slot.set(MachineState::CleanupFailed, error.to_string());
            return slot.machine();
        }
        if let Err(error @ process::JoinError::Stuck(_)) = slot.procs.close_and_join(process::JOIN)
        {
            slot.set(MachineState::CleanupFailed, error.to_string());
            return slot.machine();
        }
        if let Some(instance) = owned.instance.as_mut()
            && let Err(error) = slot
                .faults
                .cleanup(faults::Step::InstanceStop)
                .and_then(|()| instance.stop())
        {
            slot.set(MachineState::CleanupFailed, error.to_string());
            return slot.machine();
        }
        slot.procs.vm_ended();
        // The instance is gone: a machine that was kept goes too, directory and row.
        let kept = slot.kept.lock().unwrap().take();
        if let Some(kept) = kept
            && let Err(error) = kept.remove()
        {
            *slot.kept.lock().unwrap() = Some(kept);
            slot.set(MachineState::CleanupFailed, error.to_string());
            return slot.machine();
        }
        *owned = Resources::default();
        slot.net.lock().unwrap().detach();
        slot.mounts.lock().unwrap().clear();
        slot.set(MachineState::Destroyed, String::new());
        let mut registry = self.registry.lock().unwrap();
        registry.destroyed.push_back(slot.id.clone());
        if registry.destroyed.len() > RETAINED {
            let oldest = registry.destroyed.pop_front().unwrap();
            registry.machines.remove(&oldest);
        }
        slot.machine()
    }
}

impl Service {
    pub(crate) async fn build_image_stream<S>(
        &self,
        caller: Caller,
        mut stream: S,
    ) -> Result<Response<wire::BuildImageResponse>, Status>
    where
        S: Stream<Item = Result<wire::BuildImageRequest, Status>> + Unpin + Send,
    {
        use wire::build_image_request::Part;
        let inner = self.offering("build", "image builds")?;
        let _boot = inner.enter()?;
        let settings = inner.build_settings()?.clone();
        let header = match stream
            .next()
            .await
            .transpose()
            .map_err(reason::ensure)?
            .and_then(|chunk| chunk.part)
        {
            Some(Part::Header(header)) => header,
            _ => {
                return Err(reason::invalid_argument(
                    "the first message must be the header",
                ));
            }
        };
        build::dockerfile_of(&header)?;
        let dir = inner.begin_build()?;
        let sources = match &header.source {
            Some(wire::build_header::Source::Plan(plan)) => plan::copy_sources(plan),
            _ => Vec::new(),
        };
        let file = std::fs::File::create(dir.input().join("context.tar")).map_err(status_of)?;
        let mut writer = Some(ContextWriter::new(
            std::io::BufWriter::new(file),
            &header.ignore,
            settings.max_context_bytes,
            &sources,
        ));
        while let Some(chunk) = stream.next().await.transpose().map_err(reason::ensure)? {
            let mut context = writer
                .take()
                .expect("the writer is put back after every part");
            let (context, result) = tokio::task::spawn_blocking(move || {
                let result = match chunk.part {
                    Some(Part::Entry(entry)) => {
                        build::entry_of(&entry).and_then(|entry| context.entry(entry))
                    }
                    Some(Part::Data(data)) => context.data(&data),
                    _ => Err(ContextError::Malformed(
                        "expected context entries after the header".into(),
                    )),
                };
                (context, result)
            })
            .await
            .map_err(|_| reason::internal("machine task failed"))?;
            result.map_err(build::context_status)?;
            writer = Some(context);
        }
        let context = writer
            .take()
            .expect("the writer is put back after every part");
        tokio::task::spawn_blocking(move || context.finish())
            .await
            .map_err(|_| reason::internal("machine task failed"))?
            .map_err(build::context_status)?;
        struct Cancel(Arc<AtomicBool>, bool);
        impl Drop for Cancel {
            fn drop(&mut self) {
                if !self.1 {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
        }
        let mut cancel = Cancel(Arc::new(AtomicBool::new(false)), false);
        let flag = cancel.0.clone();
        let result = blocking(move || inner.build(caller, header, &dir, &flag)).await;
        cancel.1 = true;
        result
    }

    pub(crate) async fn upload_machine_file_stream<S>(
        &self,
        caller: Caller,
        mut stream: S,
    ) -> Result<Response<wire::UploadMachineFileResponse>, Status>
    where
        S: Stream<Item = Result<wire::UploadMachineFileRequest, Status>> + Unpin + Send,
    {
        use wire::upload_machine_file_request::Part;
        let inner = self.inner()?;
        let header = match stream
            .next()
            .await
            .transpose()
            .map_err(reason::ensure)?
            .and_then(|chunk| chunk.part)
        {
            Some(Part::Header(header)) => header,
            _ => {
                return Err(reason::invalid_argument(
                    "the first message must be the header",
                ));
            }
        };
        let mut data = Vec::new();
        while let Some(chunk) = stream.next().await.transpose().map_err(reason::ensure)? {
            let Some(Part::Data(bytes)) = chunk.part else {
                return Err(reason::invalid_argument(
                    "expected file data after the header",
                ));
            };
            if (data.len() + bytes.len()) as u64 > MAX_FILE {
                return Err(reason::resource_exhausted(format!(
                    "the file exceeds {MAX_FILE} bytes"
                )));
            }
            data.extend_from_slice(&bytes);
        }
        blocking(move || inner.write_file(caller, header, data)).await
    }
}

impl Service {
    pub(crate) async fn op_negotiate_capabilities(
        &self,
        _: wire::NegotiateCapabilitiesRequest,
    ) -> Result<Response<wire::NegotiateCapabilitiesResponse>, Status> {
        let inner = self.inner()?;
        Ok(Response::new(wire::NegotiateCapabilitiesResponse {
            system_disks: inner.runtime.limited().is_none(),
            bridge_network: !inner.bridges.is_empty(),
            bridges: inner.bridges.clone(),
            default_bridge: inner.default_bridge.clone().unwrap_or_default(),
            nat_network: inner.nat == Nat::Available,
            tcp_forward: inner.tcp_forward,
            live_disk_capture: inner.runtime.live_disk_capture(),
            memory_checkpoint: inner.checkpoints_available().is_ok(),
            volumes: inner.runtime.limited().is_none(),
            images: true,
            host_id: inner.images.host_id().to_owned(),
            max_archive_bytes: inner.images.limits().max_archive_bytes,
            image_pull: !inner.registries.names().is_empty(),
            registries: inner.registries.names(),
            machine_lease_ms: reclaim_bound(inner.grace).as_millis().min(u32::MAX.into()) as u32,
            files: true,
            machine_process: true,
            max_file_bytes: MAX_FILE,
            commit: inner.build.is_some(),
            build: inner.build.is_some(),
            build_networks: inner
                .build
                .as_ref()
                .map(|settings| settings.networks.clone())
                .unwrap_or_default(),
            max_context_bytes: inner
                .build
                .as_ref()
                .map_or(0, |settings| settings.max_context_bytes),
            disk_snapshots: inner.runtime.live_disk_capture(),
        }))
    }

    pub(crate) async fn op_create_volume(
        &self,
        caller: Caller,
        request: wire::CreateVolumeRequest,
    ) -> Result<Response<wire::Volume>, Status> {
        let inner = self.offering("volumes", "shared directories")?;
        blocking(move || {
            let manifest = inner
                .volumes
                .create(caller.0, &request.name, request.path.as_deref())
                .map_err(status_of)?;
            Ok(volume(&manifest, false))
        })
        .await
    }

    pub(crate) async fn op_get_volume(
        &self,
        caller: Caller,
        request: wire::GetVolumeRequest,
    ) -> Result<Response<wire::Volume>, Status> {
        let inner = self.inner()?;
        blocking(move || {
            let (manifest, mounted) = inner
                .volumes
                .open_volume(caller.0, &request.name, &request.id)
                .map_err(status_of)?;
            Ok(volume(&manifest, mounted))
        })
        .await
    }

    pub(crate) async fn op_delete_volume(
        &self,
        caller: Caller,
        request: wire::DeleteVolumeRequest,
    ) -> Result<Response<wire::Volume>, Status> {
        let inner = self.inner()?;
        blocking(move || {
            let manifest = inner
                .volumes
                .remove(caller.0, &request.name, &request.id)
                .map_err(status_of)?;
            Ok(volume(&manifest, false))
        })
        .await
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn import_disk(
        &self,
        source: std::fs::File,
        id: &str,
        role: &str,
        backend: &dyn crate::Backend,
        cancelled: &dyn Fn() -> bool,
        commit: &mut crate::embedded::ImportCommit<'_>,
    ) -> Result<Vec<u8>, Status> {
        let inner = self.inner()?;
        inner
            .store
            .import_embedded(source, id, role, backend, cancelled, &mut |publish| {
                commit(&mut || {
                    let manifest = publish().map_err(status_of)?;
                    Ok(wire::Disk {
                        disk_id: manifest.id,
                        parent_id: String::new(),
                        digest: manifest.sha256,
                    }
                    .encode_to_vec())
                })
            })
    }

    pub(crate) async fn op_get_disk(
        &self,
        caller: Caller,
        request: wire::GetDiskRequest,
    ) -> Result<Response<wire::Disk>, Status> {
        let inner = self.inner()?;
        let id = request.disk_id;
        blocking(move || {
            inner.store.visible_to(&id, caller.0).map_err(status_of)?;
            inner.store.verify(&id).map_err(status_of)?;
            disk(&inner.store, &id).map_err(status_of)
        })
        .await
    }

    pub(crate) async fn op_create_machine(
        &self,
        caller: Caller,
        request: wire::CreateMachineRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let boot = inner.enter()?;
        blocking(move || {
            let _boot = boot;
            inner.start(caller, request)
        })
        .await
    }

    pub(crate) async fn op_fork_machine(
        &self,
        caller: Caller,
        request: wire::ForkMachineRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.offering("live_disk_capture", "forks")?;
        let boot = inner.enter()?;
        blocking(move || {
            let _boot = boot;
            inner.fork(caller, request)
        })
        .await
    }

    pub(crate) async fn op_get_machine(
        &self,
        caller: Caller,
        request: wire::GetMachineRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let slot = inner.slot(&request.machine_id, caller)?;
        // A machine busy with an operation is judged by that operation.
        blocking(move || {
            if let Ok(mut owned) = slot.resources.try_lock() {
                let _ = slot.reconcile(&mut owned);
            }
            slot.refresh_network();
            Ok(slot.machine())
        })
        .await
    }

    pub(crate) async fn op_get_machine_metrics(
        &self,
        caller: Caller,
        request: wire::GetMachineMetricsRequest,
    ) -> Result<Response<wire::GetMachineMetricsResponse>, Status> {
        let name = request.name;
        let inner = self.inner()?;
        let slot = {
            let registry = inner.registry.lock().unwrap();
            registry
                .machines
                .get(&name)
                .filter(|slot| slot.uid == caller.0)
                .or_else(|| {
                    registry
                        .machines
                        .values()
                        .find(|slot| !name.is_empty() && slot.uid == caller.0 && slot.name == name)
                })
                .cloned()
                .ok_or_else(|| reason::not_found("unknown machine"))?
        };
        let started = {
            let info = slot.info.lock().unwrap();
            if info.state == MachineState::Running {
                info.started
            } else {
                None
            }
        };
        let mut result = wire::GetMachineMetricsResponse {
            cpu_percent: None,
            memory_used_bytes: None,
            memory_total_bytes: None,
            uptime_ms: started
                .map(|start| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)),
        };
        if let Some(started) = started {
            let session = slot.resources.try_lock().ok().and_then(|mut owned| {
                slot.reconcile(&mut owned).ok()?;
                owned
                    .instance
                    .as_ref()
                    .and_then(|instance| instance.metrics_session())
            });
            if let Some(session) = session {
                let (cpu, memory) = metrics::sample(session).await;
                let info = slot.info.lock().unwrap();
                if info.state == MachineState::Running && info.started == Some(started) {
                    result.cpu_percent = cpu;
                    if let Some((used, total)) = memory {
                        result.memory_used_bytes = Some(used);
                        result.memory_total_bytes = Some(total);
                    }
                }
            }
            let info = slot.info.lock().unwrap();
            result.uptime_ms = (info.state == MachineState::Running
                && info.started == Some(started))
            .then(|| u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            if result.uptime_ms.is_none() {
                result.cpu_percent = None;
                result.memory_used_bytes = None;
                result.memory_total_bytes = None;
            }
        }
        Ok(Response::new(result))
    }

    pub(crate) async fn op_exec_machine_command(
        &self,
        caller: Caller,
        request: wire::ExecMachineCommandRequest,
    ) -> Result<Response<wire::ExecMachineCommandResponse>, Status> {
        let inner = self.inner()?;
        // A caller that goes away drops this future; the command is then stopped and the
        // machine freed instead of staying busy until the command's own timeout.
        struct Cancel(Arc<AtomicBool>, bool);
        impl Drop for Cancel {
            fn drop(&mut self) {
                if !self.1 {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
        }
        let mut cancel = Cancel(Arc::new(AtomicBool::new(false)), false);
        let flag = cancel.0.clone();
        let result = blocking(move || inner.exec(caller, request, &flag)).await;
        cancel.1 = true;
        result
    }

    pub(crate) async fn op_publish_machine_image(
        &self,
        caller: Caller,
        request: wire::PublishMachineImageRequest,
    ) -> Result<Response<wire::Image>, Status> {
        let inner = self.offering("commit", "images of machines")?;
        // A caller that goes away drops this future; the commit is then stopped.
        struct Cancel(Arc<AtomicBool>, bool);
        impl Drop for Cancel {
            fn drop(&mut self) {
                if !self.1 {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
        }
        let mut cancel = Cancel(Arc::new(AtomicBool::new(false)), false);
        let flag = cancel.0.clone();
        let result = blocking(move || inner.commit(caller, request, &flag)).await;
        cancel.1 = true;
        result
    }

    pub(crate) async fn op_download_machine_file(
        &self,
        caller: Caller,
        request: wire::DownloadMachineFileRequest,
    ) -> Result<
        Response<
            tokio_stream::wrappers::ReceiverStream<
                Result<wire::DownloadMachineFileResponse, Status>,
            >,
        >,
        Status,
    > {
        let inner = self.inner()?;
        let guard = inner.enter_stream()?;
        let mut shutdown = inner.stream_shutdown.subscribe();
        let (data, guard) =
            blocking(move || inner.read_file(caller, request).map(|data| (data, guard)))
                .await?
                .into_inner();
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            let _guard = guard;
            for chunk in data.chunks(FILE_CHUNK) {
                let chunk = wire::DownloadMachineFileResponse {
                    data: chunk.to_vec(),
                };
                if send_stream(&sender, Ok(chunk), &mut shutdown)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
            receiver,
        )))
    }

    pub(crate) async fn op_stop_machine(
        &self,
        caller: Caller,
        request: wire::StopMachineRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let id = request.machine_id;
        blocking(move || inner.stop(caller, &id)).await
    }

    pub(crate) async fn op_seal_machine(
        &self,
        caller: Caller,
        request: wire::SealMachineRequest,
    ) -> Result<Response<wire::Disk>, Status> {
        let inner = self.offering("system_disks", "system disks")?;
        blocking(move || inner.seal(caller, request)).await
    }

    pub(crate) async fn op_restart_machine(
        &self,
        caller: Caller,
        request: wire::RestartMachineRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let boot = inner.enter()?;
        blocking(move || {
            let _boot = boot;
            inner.restart(caller, request)
        })
        .await
    }

    pub(crate) async fn op_start_machine_workload(
        &self,
        caller: Caller,
        request: wire::StartMachineWorkloadRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        // On a task of its own: a caller that goes away leaves the start to the host.
        tokio::spawn(workload::start(inner, caller, request))
            .await
            .map_err(|_| reason::internal("workload task failed"))?
            .map(Response::new)
    }

    pub(crate) async fn op_renew_machine_lease(
        &self,
        caller: Caller,
        request: wire::RenewMachineLeaseRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let id = request.machine_id;
        blocking(move || inner.renew_lease(caller, &id)).await
    }

    pub(crate) async fn op_list_machines(
        &self,
        caller: Caller,
        request: wire::ListMachinesRequest,
    ) -> Result<Response<wire::ListMachinesResponse>, Status> {
        let inner = self.inner()?;
        blocking(move || inner.list_machines(caller, request)).await
    }

    pub(crate) async fn op_own_machine(
        &self,
        caller: Caller,
        request: wire::OwnMachineRequest,
    ) -> Result<
        Response<tokio_stream::wrappers::ReceiverStream<Result<wire::Machine, Status>>>,
        Status,
    > {
        let inner = self.inner()?;
        let slot = inner.slot(&request.machine_id, caller)?;
        // A lease is the host's own deadline: a stream cannot stand in for it or extend it.
        if slot.lease.is_set() {
            return Err(reason::failed_precondition(
                "a leased machine is kept alive by its lease, not by an owner stream",
            ));
        }
        if slot.detached.load(Ordering::Relaxed) {
            return Err(reason::failed_precondition(
                "a detached machine has no owner: it lives until it is deleted",
            ));
        }
        let guard = inner.enter_stream()?;
        let mut shutdown = inner.stream_shutdown.subscribe();
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        // Subscribed before the first read, so that no change in between is missed.
        let mut changes = slot.changes.subscribe();
        let epoch = slot.attach();
        changes.mark_unchanged();
        tokio::spawn(async move {
            let _guard = guard;
            loop {
                if !slot.owned_by(epoch) {
                    let _ = send_stream(
                        &sender,
                        Err(reason::status(
                            Code::Aborted,
                            ErrorReason::Aborted,
                            "a newer owner attached to this machine",
                            &[],
                        )),
                        &mut shutdown,
                    )
                    .await;
                    break;
                }
                let machine = slot.machine();
                let destroyed = machine.state == MachineState::Destroyed as i32;
                // The stream is dropped when the caller cancels or its connection ends.
                if send_stream(&sender, Ok(machine), &mut shutdown)
                    .await
                    .is_err()
                    || destroyed
                {
                    break;
                }
                if *shutdown.borrow() {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => break,
                    _ = changes.changed() => {}
                    () = sender.closed() => break,
                }
            }
            slot.detach(epoch);
        });
        Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
            receiver,
        )))
    }

    pub(crate) async fn op_delete_machine(
        &self,
        caller: Caller,
        request: wire::DeleteMachineRequest,
    ) -> Result<Response<wire::Machine>, Status> {
        let inner = self.inner()?;
        let id = request.machine_id;
        blocking(move || inner.destroy(caller, &id)).await
    }

    pub(crate) async fn op_create_snapshot(
        &self,
        caller: Caller,
        request: wire::CreateSnapshotRequest,
    ) -> Result<Response<wire::Snapshot>, Status> {
        let inner = self.offering("disk_snapshots", "snapshots")?;
        blocking(move || inner.snapshot(caller, request)).await
    }

    pub(crate) async fn op_get_snapshot(
        &self,
        caller: Caller,
        request: wire::GetSnapshotRequest,
    ) -> Result<Response<wire::Snapshot>, Status> {
        let inner = self.inner()?;
        blocking(move || {
            inner
                .find_snapshot(caller, &request.name, &request.id)
                .map(|snapshot| snapshot.wire())
        })
        .await
    }

    pub(crate) async fn op_list_snapshots(
        &self,
        caller: Caller,
        request: wire::ListSnapshotsRequest,
    ) -> Result<Response<wire::ListSnapshotsResponse>, Status> {
        let inner = self.inner()?;
        blocking(move || inner.list_snapshots(caller, request)).await
    }

    pub(crate) async fn op_delete_snapshot(
        &self,
        caller: Caller,
        request: wire::DeleteSnapshotRequest,
    ) -> Result<Response<wire::Snapshot>, Status> {
        let inner = self.inner()?;
        blocking(move || inner.remove_snapshot(caller, request)).await
    }

    pub(crate) async fn op_restore_snapshot(
        &self,
        caller: Caller,
        request: wire::RestoreSnapshotRequest,
    ) -> Result<Response<wire::RestoreSnapshotResponse>, Status> {
        let inner = self.offering("memory_checkpoint", "memory snapshots")?;
        let boot = inner.enter()?;
        blocking(move || {
            let _boot = boot;
            inner.restore(caller, request)
        })
        .await
    }
}

#[tonic::async_trait]
impl MachinesService for Service {
    async fn negotiate_capabilities(
        &self,
        request: Request<wire::NegotiateCapabilitiesRequest>,
    ) -> Result<Response<wire::NegotiateCapabilitiesResponse>, Status> {
        Service::op_negotiate_capabilities(self, request.into_inner()).await
    }

    async fn load_image(
        &self,
        request: Request<tonic::Streaming<wire::LoadImageRequest>>,
    ) -> Result<Response<wire::Image>, Status> {
        let caller = Caller::of(&request);
        self.load_image_stream(caller, request.into_inner()).await
    }

    type SaveImageStream =
        tokio_stream::wrappers::ReceiverStream<Result<wire::SaveImageResponse, Status>>;

    async fn save_image(
        &self,
        request: Request<wire::SaveImageRequest>,
    ) -> Result<Response<Self::SaveImageStream>, Status> {
        Service::op_save_image(self, request.into_inner()).await
    }

    async fn list_images(
        &self,
        request: Request<wire::ListImagesRequest>,
    ) -> Result<Response<wire::ListImagesResponse>, Status> {
        Service::op_list_images(self, request.into_inner()).await
    }

    async fn inspect_image(
        &self,
        request: Request<wire::InspectImageRequest>,
    ) -> Result<Response<wire::InspectImageResponse>, Status> {
        Service::op_inspect_image(self, request.into_inner()).await
    }

    async fn pull_image(
        &self,
        request: Request<wire::PullImageRequest>,
    ) -> Result<Response<wire::Image>, Status> {
        Service::op_pull_image(self, request.into_inner()).await
    }

    async fn tag_image(
        &self,
        request: Request<wire::TagImageRequest>,
    ) -> Result<Response<wire::Image>, Status> {
        Service::op_tag_image(self, Caller::of(&request), request.into_inner()).await
    }

    async fn remove_image(
        &self,
        request: Request<wire::RemoveImageRequest>,
    ) -> Result<Response<wire::RemoveImageResponse>, Status> {
        Service::op_remove_image(self, Caller::of(&request), request.into_inner()).await
    }

    async fn prune_images(
        &self,
        request: Request<wire::PruneImagesRequest>,
    ) -> Result<Response<wire::PruneImagesResponse>, Status> {
        Service::op_prune_images(self, Caller::of(&request), request.into_inner()).await
    }

    async fn create_volume(
        &self,
        request: Request<wire::CreateVolumeRequest>,
    ) -> Result<Response<wire::Volume>, Status> {
        Service::op_create_volume(self, Caller::of(&request), request.into_inner()).await
    }

    async fn get_volume(
        &self,
        request: Request<wire::GetVolumeRequest>,
    ) -> Result<Response<wire::Volume>, Status> {
        Service::op_get_volume(self, Caller::of(&request), request.into_inner()).await
    }

    async fn delete_volume(
        &self,
        request: Request<wire::DeleteVolumeRequest>,
    ) -> Result<Response<wire::Volume>, Status> {
        Service::op_delete_volume(self, Caller::of(&request), request.into_inner()).await
    }

    async fn get_disk(
        &self,
        request: Request<wire::GetDiskRequest>,
    ) -> Result<Response<wire::Disk>, Status> {
        Service::op_get_disk(self, Caller::of(&request), request.into_inner()).await
    }

    async fn create_machine(
        &self,
        request: Request<wire::CreateMachineRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_create_machine(self, Caller::of(&request), request.into_inner()).await
    }

    async fn fork_machine(
        &self,
        request: Request<wire::ForkMachineRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_fork_machine(self, Caller::of(&request), request.into_inner()).await
    }

    async fn get_machine(
        &self,
        request: Request<wire::GetMachineRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_get_machine(self, Caller::of(&request), request.into_inner()).await
    }

    async fn get_machine_metrics(
        &self,
        request: Request<wire::GetMachineMetricsRequest>,
    ) -> Result<Response<wire::GetMachineMetricsResponse>, Status> {
        Service::op_get_machine_metrics(self, Caller::of(&request), request.into_inner()).await
    }

    async fn exec_machine_command(
        &self,
        request: Request<wire::ExecMachineCommandRequest>,
    ) -> Result<Response<wire::ExecMachineCommandResponse>, Status> {
        Service::op_exec_machine_command(self, Caller::of(&request), request.into_inner()).await
    }

    async fn build_image(
        &self,
        request: Request<tonic::Streaming<wire::BuildImageRequest>>,
    ) -> Result<Response<wire::BuildImageResponse>, Status> {
        let caller = Caller::of(&request);
        self.build_image_stream(caller, request.into_inner()).await
    }

    async fn publish_machine_image(
        &self,
        request: Request<wire::PublishMachineImageRequest>,
    ) -> Result<Response<wire::Image>, Status> {
        Service::op_publish_machine_image(self, Caller::of(&request), request.into_inner()).await
    }

    type DownloadMachineFileStream =
        tokio_stream::wrappers::ReceiverStream<Result<wire::DownloadMachineFileResponse, Status>>;

    async fn download_machine_file(
        &self,
        request: Request<wire::DownloadMachineFileRequest>,
    ) -> Result<Response<Self::DownloadMachineFileStream>, Status> {
        Service::op_download_machine_file(self, Caller::of(&request), request.into_inner()).await
    }

    async fn upload_machine_file(
        &self,
        request: Request<tonic::Streaming<wire::UploadMachineFileRequest>>,
    ) -> Result<Response<wire::UploadMachineFileResponse>, Status> {
        let caller = Caller::of(&request);
        self.upload_machine_file_stream(caller, request.into_inner())
            .await
    }

    async fn stop_machine(
        &self,
        request: Request<wire::StopMachineRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_stop_machine(self, Caller::of(&request), request.into_inner()).await
    }

    async fn seal_machine(
        &self,
        request: Request<wire::SealMachineRequest>,
    ) -> Result<Response<wire::Disk>, Status> {
        Service::op_seal_machine(self, Caller::of(&request), request.into_inner()).await
    }

    async fn restart_machine(
        &self,
        request: Request<wire::RestartMachineRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_restart_machine(self, Caller::of(&request), request.into_inner()).await
    }

    type RunMachineProcessStream =
        tokio_stream::wrappers::ReceiverStream<Result<wire::RunMachineProcessResponse, Status>>;

    async fn run_machine_process(
        &self,
        request: Request<tonic::Streaming<wire::RunMachineProcessRequest>>,
    ) -> Result<Response<Self::RunMachineProcessStream>, Status> {
        let caller = Caller::of(&request);
        self.run_machine_process_stream(caller, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn start_machine_workload(
        &self,
        request: Request<wire::StartMachineWorkloadRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_start_machine_workload(self, Caller::of(&request), request.into_inner()).await
    }

    async fn renew_machine_lease(
        &self,
        request: Request<wire::RenewMachineLeaseRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_renew_machine_lease(self, Caller::of(&request), request.into_inner()).await
    }

    async fn list_machines(
        &self,
        request: Request<wire::ListMachinesRequest>,
    ) -> Result<Response<wire::ListMachinesResponse>, Status> {
        Service::op_list_machines(self, Caller::of(&request), request.into_inner()).await
    }

    type OwnMachineStream = tokio_stream::wrappers::ReceiverStream<Result<wire::Machine, Status>>;

    async fn own_machine(
        &self,
        request: Request<wire::OwnMachineRequest>,
    ) -> Result<Response<Self::OwnMachineStream>, Status> {
        Service::op_own_machine(self, Caller::of(&request), request.into_inner()).await
    }

    async fn delete_machine(
        &self,
        request: Request<wire::DeleteMachineRequest>,
    ) -> Result<Response<wire::Machine>, Status> {
        Service::op_delete_machine(self, Caller::of(&request), request.into_inner()).await
    }

    async fn create_snapshot(
        &self,
        request: Request<wire::CreateSnapshotRequest>,
    ) -> Result<Response<wire::Snapshot>, Status> {
        Service::op_create_snapshot(self, Caller::of(&request), request.into_inner()).await
    }

    async fn get_snapshot(
        &self,
        request: Request<wire::GetSnapshotRequest>,
    ) -> Result<Response<wire::Snapshot>, Status> {
        Service::op_get_snapshot(self, Caller::of(&request), request.into_inner()).await
    }

    async fn list_snapshots(
        &self,
        request: Request<wire::ListSnapshotsRequest>,
    ) -> Result<Response<wire::ListSnapshotsResponse>, Status> {
        Service::op_list_snapshots(self, Caller::of(&request), request.into_inner()).await
    }

    async fn delete_snapshot(
        &self,
        request: Request<wire::DeleteSnapshotRequest>,
    ) -> Result<Response<wire::Snapshot>, Status> {
        Service::op_delete_snapshot(self, Caller::of(&request), request.into_inner()).await
    }

    async fn restore_snapshot(
        &self,
        request: Request<wire::RestoreSnapshotRequest>,
    ) -> Result<Response<wire::RestoreSnapshotResponse>, Status> {
        Service::op_restore_snapshot(self, Caller::of(&request), request.into_inner()).await
    }
}
pub(super) mod addressing;
mod build;
mod commit;
mod files;
mod images;
mod metrics;
mod mounts;
mod network;
mod plan;
mod process;
pub(super) mod qemu;
mod shutdown;
mod snapshots;
mod workload;

#[cfg(test)]
#[path = "../../tests/unit/host_grpc_machines.rs"]
mod tests;
