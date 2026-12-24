//! Snapshots: a running machine's disk, or its disk and memory, saved under a name. Disk
//! snapshots are in [`crate::disk_snapshots`] and start machines like an image does; memory
//! snapshots live as long as this host, which restores machines from them.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak, atomic::Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tonic::{Code, Status};

use super::mounts::{MountSource, directories_of};
use super::wire::{self, MachineState};
use super::{
    BootFailure, Caller, DEFAULT_START, Inner, Instance, MAX_START, NEVER, RETAINED, Registry,
    Resources, Slot, bounded, guest_succeeds, network, new_id, replayed, resolve, scoped,
    status_of, timestamp,
};
use crate::disk_snapshots::{DISK, DiskFiles, DiskSnapshot, Reservation};
use crate::host_grpc::reason::{self, ErrorReason};
use crate::{DiskLease, ExitStatus, FrozenDisk, MachineResources, MemoryImage};

const DEFAULT_SNAPSHOT: Duration = Duration::from_secs(120);
const MAX_SNAPSHOT: Duration = Duration::from_secs(600);
const CLOCK_TIMEOUT: Duration = Duration::from_secs(10);
/// The largest difference between guest and host clock that counts as refreshed.
const CLOCK_TOLERANCE_SECS: i64 = 5;
/// What a restored machine still shares with its source and with other restores: the host
/// refreshes nothing but the clock.
const SHARED_IDENTITY: [&str; 5] = [
    "machine-id",
    "ssh-host-keys",
    "hostname",
    "boot-id",
    "entropy",
];

/// A saved disk and memory. Dropping the last handle deletes the files and releases the
/// view and the disk lease, so a restore in progress outlives a removal of its snapshot.
pub(super) struct Saved {
    id: String,
    name: String,
    source_machine_id: String,
    /// What the snapshot reports: empty when the source was itself a fork or a restore.
    disk_id: String,
    /// The sealed disk the view's chain runs through, leased for as long as the snapshot lives.
    base_disk: String,
    created_unix_ms: i64,
    shape: MachineResources,
    compatibility: Vec<(String, String)>,
    directory: PathBuf,
    image: MemoryImage,
    view: Arc<FrozenDisk>,
    /// The mounts of the source, as its machine reported them, and what they referred to: the
    /// live directories when `copied` is false, else this snapshot's own copies, which are only
    /// ever copied again.
    mounts: Vec<wire::Mount>,
    copied: bool,
    sources: Vec<MountSource>,
    /// Space of the files above.
    bytes: u64,
    _lease: Option<DiskLease>,
    /// The files the view's chain runs through when the source started from a disk snapshot.
    base: Option<Arc<DiskFiles>>,
}

impl Drop for Saved {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Saved {
    pub(super) fn wire(&self) -> wire::Snapshot {
        wire::Snapshot {
            name: self.name.clone(),
            source_machine_id: self.source_machine_id.clone(),
            disk_id: self.disk_id.clone(),
            create_time: Some(timestamp(self.created_unix_ms)),
            cpus: self.shape.cpus,
            memory_mib: self.shape.memory_mib,
            compatibility: self
                .compatibility
                .iter()
                .map(|(property, value)| wire::Fact {
                    property: property.clone(),
                    value: value.clone(),
                })
                .collect(),
            contains_memory: true,
            id: self.id.clone(),
            size_bytes: self.bytes,
            ..Default::default()
        }
    }
}

/// A finished snapshot of either kind.
pub(super) enum Snapshot {
    Disk(DiskSnapshot),
    Memory(Arc<Saved>),
}

impl Snapshot {
    fn id(&self) -> &str {
        match self {
            Self::Disk(snapshot) => &snapshot.id,
            Self::Memory(saved) => &saved.id,
        }
    }

    pub(super) fn wire(&self) -> wire::Snapshot {
        let snapshot = match self {
            Self::Disk(snapshot) => snapshot,
            Self::Memory(saved) => return saved.wire(),
        };
        wire::Snapshot {
            name: snapshot.name.clone(),
            source_machine_id: snapshot.source_machine_id.clone(),
            disk_id: snapshot.disk_id.clone(),
            create_time: Some(timestamp(snapshot.created_unix_ms)),
            cpus: snapshot.cpus,
            memory_mib: snapshot.memory_mib,
            id: snapshot.id.clone(),
            size_bytes: snapshot.bytes,
            image_digest: snapshot.image_digest.clone(),
            image_reference: snapshot.image_reference.clone(),
            ..Default::default()
        }
    }
}

/// What a repeated request_id returns.
#[derive(Clone)]
pub(super) enum SnapshotReplay {
    Memory(Weak<SnapshotSlot>),
    /// The snapshot's ID; `None` once taking it failed, and while it runs, which holds the lock.
    Disk(Arc<Mutex<Option<String>>>),
}

fn not_retained() -> Status {
    reason::failed_precondition("the snapshot of this request is not retained")
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn allocated(path: &Path) -> u64 {
    std::fs::File::open(path)
        .and_then(|file| nestlet_vmm::sys::allocated(&file))
        .unwrap_or(0)
}

/// A snapshot name's reservation. Locked from admission to the end of the checkpoint, so a
/// replay waits for the outcome; `None` once that failed, and while it runs.
#[derive(Default)]
pub(super) struct SnapshotSlot {
    saved: Mutex<Option<Arc<Saved>>>,
}

/// The first property that differs between what a snapshot recorded and this host.
fn incompatibility(recorded: &[(String, String)], current: &[(String, String)]) -> Option<String> {
    let find = |facts: &[(String, String)], property: &str| {
        facts
            .iter()
            .find(|(name, _)| name == property)
            .map(|(_, value)| value.clone())
    };
    let mut properties: Vec<&String> = recorded.iter().chain(current).map(|(p, _)| p).collect();
    properties.sort();
    properties.dedup();
    properties
        .into_iter()
        .find(|property| find(recorded, property) != find(current, property))
        .cloned()
}

pub(super) fn host_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// Set the guest clock to the host's and read it back; false unless both steps agree.
fn refresh_clock(instance: &dyn Instance) -> bool {
    let run = |argv: &[&str]| {
        instance
            .exec(
                argv.iter().map(|arg| (*arg).to_owned()).collect(),
                CLOCK_TIMEOUT,
                64,
                &NEVER,
            )
            .ok()
            .filter(|run| matches!(run.status, ExitStatus::Code(0)))
    };
    run(&["date", "-u", "-s", &format!("@{}", host_seconds())]).is_some()
        && run(&["date", "+%s"])
            .and_then(|run| {
                String::from_utf8(run.stdout.bytes)
                    .ok()?
                    .trim()
                    .parse::<i64>()
                    .ok()
            })
            .is_some_and(|guest| (guest - host_seconds()).abs() < CLOCK_TOLERANCE_SECS)
}

impl Inner {
    pub(super) fn checkpoints_available(&self) -> Result<(), Status> {
        self.offers("memory_checkpoint", "memory snapshots")?;
        (self.runtime.memory_checkpoint() && self.runtime.live_disk_capture())
            .then_some(())
            .ok_or_else(|| {
                reason::failed_precondition("memory checkpoints are unavailable on this host")
            })
    }

    /// The finished snapshot called `name`; a non-empty `id` must be the one it was issued for.
    pub(super) fn find_snapshot(
        &self,
        caller: Caller,
        name: &str,
        id: &str,
    ) -> Result<Snapshot, Status> {
        let saved = self
            .registry
            .lock()
            .unwrap()
            .snapshots
            .get(&scoped(caller, name))
            .and_then(|slot| (*slot.saved.try_lock().ok()?).clone())
            // Another process may have a disk snapshot of this name; the handle tells which.
            .filter(|saved| id.is_empty() || saved.id == id);
        let snapshot = match saved {
            Some(saved) => Snapshot::Memory(saved),
            None => Snapshot::Disk(
                self.disk_snapshots
                    .get(caller.0, name)
                    .map_err(status_of)?
                    .ok_or_else(|| reason::not_found("unknown snapshot"))?,
            ),
        };
        if !id.is_empty() && snapshot.id() != id {
            return Err(reason::not_found(
                "the snapshot handle is stale: it was removed and taken again",
            ));
        }
        Ok(snapshot)
    }

    /// The disk snapshot to start a machine from.
    pub(super) fn disk_snapshot_to_start(
        &self,
        caller: Caller,
        name: &str,
        id: &str,
    ) -> Result<DiskSnapshot, Status> {
        match self.find_snapshot(caller, name, id)? {
            Snapshot::Disk(snapshot) => Ok(snapshot),
            Snapshot::Memory(_) => Err(reason::failed_precondition(format!(
                "snapshot {name} contains memory: restore it instead of starting a machine from it"
            ))),
        }
    }

    /// One page of the caller's snapshots of both kinds, by snapshot ID.
    pub(super) fn list_snapshots(
        &self,
        caller: Caller,
        request: wire::ListSnapshotsRequest,
    ) -> Result<wire::ListSnapshotsResponse, Status> {
        let mut snapshots: Vec<Snapshot> = self
            .registry
            .lock()
            .unwrap()
            .snapshots
            .iter()
            .filter_map(|(key, slot)| {
                let saved = (*slot.saved.try_lock().ok()?).clone()?;
                (*key == scoped(caller, &saved.name)).then_some(Snapshot::Memory(saved))
            })
            .collect();
        let disks = self.disk_snapshots.list(caller.0).map_err(status_of)?;
        snapshots.extend(disks.into_iter().map(Snapshot::Disk));
        snapshots.sort_by(|a, b| a.id().cmp(b.id()));
        let (page, next_page_token) = crate::host_grpc::paging::page(
            "snapshots",
            request.page_size,
            &request.page_token,
            snapshots,
            Snapshot::id,
        )
        .map_err(|status| *status)?;
        Ok(wire::ListSnapshotsResponse {
            snapshots: page.iter().map(Snapshot::wire).collect(),
            next_page_token,
        })
    }

    /// Record a request that takes a new name, or return the outcome of a request_id seen before.
    fn admit_snapshot(
        &self,
        registry: &mut Registry,
        caller: Caller,
        request: &wire::CreateSnapshotRequest,
        fingerprint: String,
        replay: SnapshotReplay,
    ) -> Result<Option<SnapshotReplay>, Status> {
        let request_id = scoped(caller, &request.request_id);
        if let Some((previous, original)) = registry.snapshot_replays.get(&request_id) {
            if *previous != fingerprint {
                return Err(reason::already_exists(
                    "request_id was used with different input",
                ));
            }
            return Ok(Some(original.clone()));
        }
        // The names of both kinds are one set.
        if registry
            .snapshots
            .contains_key(&scoped(caller, &request.name))
            || self
                .disk_snapshots
                .taken(caller.0, &request.name)
                .map_err(status_of)?
        {
            return Err(reason::already_exists("snapshot name is in use"));
        }
        registry
            .snapshot_replays
            .insert(request_id.clone(), (fingerprint, replay));
        registry.snapshot_replay_order.push_back(request_id);
        if registry.snapshot_replay_order.len() > RETAINED {
            let oldest = registry.snapshot_replay_order.pop_front().unwrap();
            registry.snapshot_replays.remove(&oldest);
        }
        Ok(None)
    }

    pub(super) fn snapshot(
        &self,
        caller: Caller,
        request: wire::CreateSnapshotRequest,
    ) -> Result<wire::Snapshot, Status> {
        if request.request_id.is_empty() || request.request_id.len() > 128 {
            return Err(reason::invalid_argument("request_id must be 1-128 bytes"));
        }
        crate::system_disks::valid_name(&request.name).map_err(status_of)?;
        if request.source.is_empty() {
            return Err(reason::invalid_argument("source is required"));
        }
        let timeout = bounded(
            request.timeout_ms,
            DEFAULT_SNAPSHOT,
            MAX_SNAPSHOT,
            "timeout_ms",
        )?;
        let of_disk = match wire::SnapshotKind::try_from(request.kind) {
            Ok(wire::SnapshotKind::Disk) => true,
            Ok(wire::SnapshotKind::Memory | wire::SnapshotKind::Unspecified) => false,
            Err(_) => return Err(reason::invalid_argument("unknown snapshot kind")),
        };
        if !of_disk {
            self.checkpoints_available()?;
        } else if !self.runtime.live_disk_capture() {
            return Err(reason::failed_precondition(
                "disk snapshots are unavailable on this host",
            ));
        } else if request.volume_mode != wire::VolumeCheckpointMode::Unspecified as i32 {
            return Err(reason::invalid_argument(
                "a disk snapshot does not contain mounted directories and takes no volume_mode",
            ));
        }
        let mut registry = self.registry.lock().unwrap();
        let source = resolve(&registry, &request.source, caller)?;
        if !of_disk {
            source.require_system_disk("snapshotted with its memory")?;
        }
        // The source is part of the input by identity, so a name that moved is a new request.
        let fingerprint = format!(
            "snapshot {} {:?}",
            source.id,
            wire::CreateSnapshotRequest {
                source: String::new(),
                ..request.clone()
            }
        );
        let forget = |registry: &mut Registry| {
            let request_id = scoped(caller, &request.request_id);
            registry.snapshot_replays.remove(&request_id);
            registry
                .snapshot_replay_order
                .retain(|id| *id != request_id);
        };
        let failed = || reason::aborted("the original snapshot of this request failed");
        // Either outcome is locked from admission until the snapshot is complete, so a replay
        // waits for it.
        if of_disk {
            let outcome = Arc::new(Mutex::new(None));
            let mut done = outcome.lock().unwrap();
            let replay = SnapshotReplay::Disk(outcome.clone());
            if let Some(original) =
                self.admit_snapshot(&mut registry, caller, &request, fingerprint, replay)?
            {
                drop(registry);
                let SnapshotReplay::Disk(original) = original else {
                    unreachable!("the fingerprint contains the kind")
                };
                let id = original.lock().unwrap().clone().ok_or_else(failed)?;
                return self
                    .find_snapshot(caller, &request.name, &id)
                    .map(|snapshot| snapshot.wire())
                    .map_err(|_| not_retained());
            }
            // Holds the name in this process: the database may make the reservation wait, which
            // must not hold up every other operation.
            let name = scoped(caller, &request.name);
            registry.snapshots.insert(name.clone(), Arc::default());
            drop(registry);
            let reserved = new_id().and_then(|id| {
                self.disk_snapshots.reserve(DiskSnapshot {
                    id,
                    owner: caller.0,
                    name: request.name.clone(),
                    source_machine_id: source.id.clone(),
                    disk_id: source.reported_disk(),
                    image_digest: source.image_digest.clone(),
                    image_reference: source.image_reference.clone(),
                    cpus: source.shape.cpus,
                    memory_mib: source.shape.memory_mib,
                    bytes: 0,
                    created_unix_ms: now_unix_ms(),
                })
            });
            let result = reserved
                .map_err(status_of)
                .and_then(|reserved| self.save_disk(&source, reserved, timeout));
            *done = result.as_ref().ok().map(|snapshot| snapshot.id.clone());
            drop(done);
            let mut registry = self.registry.lock().unwrap();
            registry.snapshots.remove(&name);
            if result.is_err() {
                forget(&mut registry);
            }
            return result.map(|snapshot| Snapshot::Disk(snapshot).wire());
        }
        let slot = Arc::new(SnapshotSlot::default());
        let mut saved = slot.saved.lock().unwrap();
        let replay = SnapshotReplay::Memory(Arc::downgrade(&slot));
        if let Some(original) =
            self.admit_snapshot(&mut registry, caller, &request, fingerprint, replay)?
        {
            drop(registry);
            let SnapshotReplay::Memory(original) = original else {
                unreachable!("the fingerprint contains the kind")
            };
            let original = original.upgrade().ok_or_else(not_retained)?;
            let original = original.saved.lock().unwrap();
            return original
                .as_ref()
                .map(|saved| saved.wire())
                .ok_or_else(failed);
        }
        let name = scoped(caller, &request.name);
        registry.snapshots.insert(name.clone(), slot.clone());
        drop(registry);
        match self.save(&source, &request, timeout) {
            Ok(done) => {
                let snapshot = done.wire();
                *saved = Some(Arc::new(done));
                Ok(snapshot)
            }
            Err(status) => {
                drop(saved);
                let mut registry = self.registry.lock().unwrap();
                registry.snapshots.remove(&name);
                forget(&mut registry);
                Err(status)
            }
        }
    }

    /// Save the source's disk alone, locking it only while it is frozen or copied.
    fn save_disk(
        &self,
        source: &Slot,
        reserved: Reservation<'_>,
        timeout: Duration,
    ) -> Result<DiskSnapshot, Status> {
        let view = {
            let mut owned = source.resources.lock().unwrap();
            source.reconcile(&mut owned)?;
            let instance = owned
                .instance
                .as_mut()
                .expect("a running machine has its instance");
            if source.image_digest.is_empty() {
                guest_succeeds(&**instance, &["sync"])?;
                let view = instance.capture(timeout).map_err(status_of)?;
                source.frozen.store(true, Ordering::SeqCst);
                // The view reads the disks below it until it is copied, even if the source goes.
                Some((view, self.base_lease(&source.disk_id)?, owned.base.clone()))
            } else {
                instance
                    .export_image_disk(reserved.dir(), timeout)
                    .map_err(status_of)?;
                None
            }
        };
        match &view {
            Some((view, ..)) => {
                self.runtime
                    .flatten(view.path(), &reserved.dir().join(DISK), timeout)
            }
            None => self.runtime.settle_image_disk(reserved.dir(), timeout),
        }
        .and_then(|()| reserved.commit())
        .map_err(status_of)
    }

    /// Quiesce the source and save its disk and memory, locking it for the checkpoint only.
    fn save(
        &self,
        source: &Slot,
        request: &wire::CreateSnapshotRequest,
        timeout: Duration,
    ) -> Result<Saved, Status> {
        let compatibility = self.runtime.compatibility().map_err(status_of)?;
        let mut owned = source.resources.lock().unwrap();
        source.reconcile(&mut owned)?;
        if source
            .lan
            .as_ref()
            .is_some_and(|lan| lan.plan.mode != network::Mode::Nat)
        {
            return Err(reason::failed_precondition(
                "a machine attached to a bridge cannot be snapshotted: bridge networking is unsupported",
            ));
        }
        if source.nat {
            return Err(reason::failed_precondition(
                "a machine with NAT networking cannot be snapshotted",
            ));
        }
        let lease = self.base_lease(&source.disk_id)?;
        // `+` is not a name character: no two users' snapshots share a directory.
        let directory = self
            .scratch
            .join("snapshots")
            .join(format!("{}+{}", source.uid, request.name));
        let instance = owned
            .instance
            .as_mut()
            .expect("a running machine has its instance");
        guest_succeeds(&**instance, &["sync"])?;
        // Before anything is saved: a missing mode or a failed copy publishes no snapshot.
        let source_mounts = source.mounts.lock().unwrap().clone();
        let kept = self.derive_mounts(
            source.uid,
            &source_mounts,
            &owned.mounts,
            request.volume_mode,
        )?;
        let instance = owned
            .instance
            .as_mut()
            .expect("a running machine has its instance");
        // The capture moves the machine onto a new layer even when the save fails after it,
        // and a seal would publish that layer without its backing view.
        source.frozen.store(true, Ordering::SeqCst);
        // Nothing may fail once the guest's memory is on disk: only `Saved` removes it.
        let id = new_id().map_err(status_of)?;
        let checkpoint = instance
            .checkpoint(&directory, timeout)
            .map_err(status_of)?;
        Ok(Saved {
            id,
            name: request.name.clone(),
            source_machine_id: source.id.clone(),
            disk_id: source.reported_disk(),
            base_disk: source.disk_id.clone(),
            created_unix_ms: now_unix_ms(),
            bytes: [&checkpoint.memory, &checkpoint.vars, checkpoint.view.path()]
                .into_iter()
                .map(allocated)
                .sum(),
            base: owned.base.clone(),
            shape: source.shape,
            compatibility,
            directory,
            image: MemoryImage {
                memory: checkpoint.memory,
                vars: checkpoint.vars,
            },
            view: checkpoint.view,
            copied: request.volume_mode == wire::VolumeCheckpointMode::Copy as i32,
            mounts: kept.mounts,
            sources: kept.sources,
            _lease: lease,
        })
    }

    pub(super) fn remove_snapshot(
        &self,
        caller: Caller,
        reference: wire::DeleteSnapshotRequest,
    ) -> Result<wire::Snapshot, Status> {
        let saved = match self.find_snapshot(caller, &reference.name, &reference.id)? {
            Snapshot::Memory(saved) => saved,
            Snapshot::Disk(snapshot) => {
                if !self.disk_snapshots.remove(&snapshot).map_err(status_of)? {
                    return Err(reason::not_found("unknown snapshot"));
                }
                return Ok(Snapshot::Disk(snapshot).wire());
            }
        };
        let key = scoped(caller, &reference.name);
        let mut registry = self.registry.lock().unwrap();
        // The name may have been removed and taken again since the lookup.
        let current = registry
            .snapshots
            .get(&key)
            .and_then(|slot| (*slot.saved.try_lock().ok()?).clone());
        if !current.is_some_and(|current| Arc::ptr_eq(&current, &saved)) {
            return Err(reason::not_found("unknown snapshot"));
        }
        registry.snapshots.remove(&key);
        Ok(saved.wire())
    }

    pub(super) fn restore(
        &self,
        caller: Caller,
        request: wire::RestoreSnapshotRequest,
    ) -> Result<wire::RestoreSnapshotResponse, Status> {
        if request.request_id.is_empty() || request.request_id.len() > 128 {
            return Err(reason::invalid_argument("request_id must be 1-128 bytes"));
        }
        if request.name.len() > 128 || request.name.chars().any(char::is_control) {
            return Err(reason::invalid_argument("invalid machine name"));
        }
        if request.snapshot.is_empty() {
            return Err(reason::invalid_argument("snapshot is required"));
        }
        let timeout = bounded(
            request.start_timeout_ms,
            DEFAULT_START,
            MAX_START,
            "start_timeout_ms",
        )?;
        self.checkpoints_available()?;
        let saved = match self.find_snapshot(caller, &request.snapshot, &request.snapshot_id)? {
            Snapshot::Memory(saved) => saved,
            Snapshot::Disk(_) => {
                return Err(reason::failed_precondition(format!(
                    "snapshot {} contains no memory: start a machine from it instead of restoring it",
                    request.snapshot
                )));
            }
        };
        let current = self.runtime.compatibility().map_err(status_of)?;
        if let Some(property) = incompatibility(&saved.compatibility, &current) {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::IncompatibleSnapshot,
                format!("incompatible snapshot: {property}"),
                &[("property", &property)],
            ));
        }
        let slot = Slot::new(
            caller.0,
            request.name.clone(),
            saved.base_disk.clone(),
            Default::default(),
            None,
            saved.shape,
            true,
            self.grace,
        )
        .map_err(status_of)?;
        // Held from reservation to the end of the boot, so a replay waits for the outcome.
        let mut owned = slot.resources.lock().unwrap();
        let fingerprint = format!(
            "restore {} {:?}",
            saved.id,
            wire::RestoreSnapshotRequest {
                snapshot: String::new(),
                ..request.clone()
            }
        );
        let key = scoped(caller, &request.request_id);
        let admitted = self.admit(&mut self.registry.lock().unwrap(), &slot, &key, fingerprint)?;
        let result = |slot: &Slot| wire::RestoreSnapshotResponse {
            machine: Some(slot.machine()),
            clock_refreshed: slot.clock_refreshed.load(Ordering::SeqCst),
            shared_identity: SHARED_IDENTITY.map(str::to_owned).to_vec(),
        };
        if let Some(original) = admitted {
            drop(owned);
            replayed(&original)?;
            return Ok(result(&original));
        }
        let discard = || self.discard(&slot, &key);
        let lease = match self.base_lease(&saved.base_disk) {
            Ok(lease) => lease,
            Err(status) => {
                discard();
                return Err(status);
            }
        };
        // Each restore of a snapshot that copied its directories takes copies of its own.
        let mode = if saved.copied {
            wire::VolumeCheckpointMode::Copy
        } else {
            wire::VolumeCheckpointMode::Shared
        };
        let mounted = match self.derive_mounts(caller.0, &saved.mounts, &saved.sources, mode as i32)
        {
            Ok(mounted) => mounted,
            Err(status) => {
                discard();
                return Err(status);
            }
        };
        let directories = directories_of(caller.0, &mounted.mounts, &mounted.sources);
        let _faults = slot.faults.scope();
        match self.runtime.restore(
            saved.view.clone(),
            saved.image.clone(),
            saved.shape,
            &directories,
            timeout,
        ) {
            Ok(instance) => {
                *owned = Resources {
                    instance: Some(instance),
                    mounts: mounted.sources,
                    _lease: lease,
                    base: saved.base.clone(),
                    ..Resources::default()
                };
                *slot.mounts.lock().unwrap() = mounted.mounts;
                slot.set(MachineState::Running, String::new());
                let instance = owned.instance.as_deref().expect("just stored");
                slot.clock_refreshed
                    .store(refresh_clock(instance), Ordering::SeqCst);
                Ok(result(&slot))
            }
            Err(BootFailure {
                message,
                retained: None,
                ..
            }) => {
                discard();
                Err(reason::internal(message))
            }
            Err(BootFailure {
                message,
                retained: Some(instance),
                ..
            }) => {
                *owned = Resources {
                    instance: Some(instance),
                    mounts: mounted.sources,
                    _lease: lease,
                    base: saved.base.clone(),
                    ..Resources::default()
                };
                slot.set(MachineState::CleanupFailed, message.clone());
                Err(reason::internal(format!(
                    "{message}; machine {} keeps its resources until it is destroyed",
                    slot.id
                )))
            }
        }
    }
}
