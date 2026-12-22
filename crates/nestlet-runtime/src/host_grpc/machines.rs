//! `nestlet.machines.v1.MachinesService`: machines booted from sealed system disks.
//!
//! Machines live for the host session. Every blocking QEMU or guest call runs on the blocking
//! pool, and a dropped host drops its workspaces, which stops them.
// tonic's `Status` is the error type of every handler here.
#![allow(clippy::result_large_err)]
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs, io,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use prost::Message as _;
use sha2::{Digest, Sha256};
use tokio_stream::{Stream, StreamExt};
use tonic::{Code, Request, Response, Status};

use super::faults;
use super::reason::{self, ErrorReason};
use crate::build::BuildSettings;
use crate::build::context::{ContextError, ContextWriter};
use crate::kept::{Adoptable, KeptMachine, MachineStore};
use crate::pull_layout;
use crate::shared_volume::{Share, copy_as_owner};
use crate::volumes::check_mount_paths;
use crate::{
    Backend, Checkpoint, DiskLease, DiskManifest, ExitStatus, FrozenDisk, Host, ImageCatalog,
    ImageInfo, ImagePin, LogMode, MachineResources, MemoryImage, NetworkConfig, OutputCallback,
    ProcessOutcome, ProcessRequest, PullLimits, Reference, Registries, SystemDiskStore,
    SystemWorkspaceConfig, TcpForward, VolumeLease, VolumeStore, Workspace,
    WorkspaceProcessRequest,
};
use nestlet_protocol::v3::{
    ConfigureLanRequest, DhcpLan, StaticLan, configure_lan_request as lan_request,
};
#[cfg(feature = "fault-injection")]
pub(in crate::host_grpc) use process::Events;
pub(in crate::host_grpc) use process::ProcessHost;
use process::Procs;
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
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a host that is stopping gives a kept machine's guest to power off.
const KEEP_TIMEOUT: Duration = Duration::from_secs(20);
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
const DEFAULT_OUTPUT: usize = 64 * 1024;
/// How often a running command looks at whether its caller is still there.
const CANCEL_POLL: Duration = Duration::from_millis(100);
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

/// A host directory the guest mounts over virtio-fs, served by one daemon for as long as the
/// machine's VM runs.
#[derive(Clone, Debug)]
pub(super) struct DirectoryMount {
    /// The user whose access bounds what the guest can reach.
    pub(super) owner: u32,
    pub(super) source: PathBuf,
    pub(super) guest_path: String,
    pub(super) read_only: bool,
    pub(super) guest_uid: u32,
    pub(super) guest_gid: u32,
}

/// The tag the guest mounts the `index`th directory by.
fn tag(index: usize) -> String {
    format!("nstdir{index}")
}

/// The commands, run one by one as guest root, that mount each directory by its tag. A restored
/// guest still holds the mounts of the machine that was saved, whose daemon is gone, so those
/// are detached first.
fn directory_commands(directories: &[DirectoryMount], remount: bool) -> Vec<Vec<String>> {
    let argv = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let mut commands = Vec::new();
    for (index, directory) in directories.iter().enumerate() {
        let path = directory.guest_path.as_str();
        if remount {
            commands.push(argv(&["umount", "-l", path]));
        }
        commands.push(argv(&["mkdir", "-p", path]));
        let mut mount = argv(&["mount", "-t", "virtiofs"]);
        if directory.read_only {
            mount.extend(argv(&["-o", "ro"]));
        }
        mount.extend([tag(index), path.to_owned()]);
        commands.push(mount);
    }
    commands
}

/// What a machine mounts besides its disk.
#[derive(Clone, Copy, Default)]
struct Mounts<'a> {
    volumes: &'a [VolumeMount],
    directories: &'a [DirectoryMount],
}

/// A host directory a machine is using, kept until the machine's VM has exited.
#[derive(Clone)]
enum MountSource {
    /// A registered volume; its registration cannot be removed meanwhile.
    Volume(Arc<VolumeLease>),
    /// Host-managed data of a snapshot, fork or restore.
    Copy(Arc<CopyDir>),
}

impl MountSource {
    fn path(&self) -> &Path {
        match self {
            Self::Volume(lease) => lease.path(),
            Self::Copy(copy) => &copy.path,
        }
    }
}

/// A host-managed independent copy of a directory, removed (and only it) with its last holder.
struct CopyDir {
    store: Arc<VolumeStore>,
    owner: u32,
    path: PathBuf,
}

impl Drop for CopyDir {
    fn drop(&mut self) {
        if let Err(error) = self.store.remove_copy(self.owner, &self.path) {
            eprintln!(
                "nestletd: cannot remove the copy {}: {error}",
                self.path.display()
            );
        }
    }
}

/// The mounts a machine reports and the host directories behind them, in the same order.
#[derive(Default)]
struct Mounted {
    mounts: Vec<wire::Mount>,
    sources: Vec<MountSource>,
}

/// The directories the guest mounts: `mounts` as normalized by [`normalize_mounts`], backed by
/// `sources`.
fn directories_of(
    owner: u32,
    mounts: &[wire::Mount],
    sources: &[MountSource],
) -> Vec<DirectoryMount> {
    mounts
        .iter()
        .zip(sources)
        .map(|(mount, source)| DirectoryMount {
            owner,
            source: source.path().to_owned(),
            guest_path: mount.path.clone(),
            // Absent never reaches here; if it did, the safe choice is read-only.
            read_only: mount.read_only.unwrap_or(true),
            guest_uid: mount.guest_uid.unwrap_or(0),
            guest_gid: mount.guest_gid.unwrap_or(0),
        })
        .collect()
}

/// Require an explicit access mode on every mount and fill in the guest owner the host reports.
fn normalize_mounts(mounts: &[wire::Mount]) -> Result<Vec<wire::Mount>, Status> {
    mounts
        .iter()
        .map(|mount| {
            if mount.read_only.is_none() {
                return Err(reason::invalid_argument(format!(
                    "read_only is required for the mount at {}",
                    mount.path
                )));
            }
            Ok(wire::Mount {
                guest_uid: Some(mount.guest_uid.unwrap_or(0)),
                guest_gid: Some(mount.guest_gid.unwrap_or(0)),
                ..mount.clone()
            })
        })
        .collect()
}

/// Wait for each volume's device (udev names it after the disk serial) and mount it.
/// Paths were validated to the characters `[A-Za-z0-9_./-]`, so single quotes are safe.
fn mount_script(volumes: &[VolumeMount]) -> String {
    let mut script = String::from("set -e\n");
    for (index, volume) in volumes.iter().enumerate() {
        let device = format!("/dev/disk/by-id/virtio-nstvol{index}");
        script += &format!(
            "for i in $(seq 100); do [ -b {device} ] && break; sleep 0.1; done\n\
             mkdir -p '{path}'\nmount -o noatime {device} '{path}'\n",
            path = volume.guest_path
        );
    }
    script
}

/// The QEMU-facing part, replaceable in tests.
pub(super) trait Runtime: Send + Sync + 'static {
    /// Keep run files and captured views under `dir`, this host's private scratch directory.
    fn use_scratch(&mut self, _dir: &Path) {}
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
    /// Boot the prepared root filesystem of the local OCI image at `layout`, offline unless
    /// `network` asks for user-mode networking, and return once the guest accepts control,
    /// within `timeout`. Commands run inside the image. With `kept`, the machine's disks
    /// live in that directory, with their base disks linked into it, so that the machine
    /// can outlive the host (see [`Instance::keep`]).
    fn boot_image(
        &self,
        layout: &Path,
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
    /// Where run files and captured views live: the host's scratch directory (`disk_root`
    /// until `use_scratch`). A capture hard-links a run file, so they share a file system.
    session: PathBuf,
    /// Prepares images and boots them with the controlled kernel.
    host: Arc<Host>,
    qemu_img: PathBuf,
}

impl QemuRuntime {
    pub(super) fn new(
        backend: Arc<dyn Backend>,
        disk_root: PathBuf,
        host: Arc<Host>,
        qemu_img: PathBuf,
    ) -> Self {
        Self {
            backend,
            session: disk_root.clone(),
            disk_root,
            host,
            qemu_img,
        }
    }
}
/// What a launch continues from, besides the disk.
#[derive(Default)]
struct Origin {
    /// The captured view the disk is, kept alive by the machine.
    pin: Option<Arc<FrozenDisk>>,
    /// The memory to resume instead of booting.
    restore: Option<MemoryImage>,
}

/// Start one daemon per directory, and describe the devices that connect a VM to them.
fn serve(
    directories: &[DirectoryMount],
    backend: &dyn Backend,
    qemu_img: &Path,
    timeout: Duration,
) -> Result<(Vec<Share>, Vec<nestlet_vmm::FilesystemAttach>), BootFailure> {
    let refused = |error: io::Error| BootFailure {
        message: format!("serve directories: {error}"),
        retained: None,
        network_unavailable: false,
    };
    if directories.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    #[cfg(target_os = "linux")]
    let owned = backend.process_owner();
    #[cfg(target_os = "linux")]
    let virtiofsd = if owned.is_some() {
        qemu_img
            .parent()
            .ok_or_else(|| refused(io::Error::other("qemu-img has no engine directory")))?
            .join("virtiofsd")
    } else {
        crate::host::tool("virtiofsd", None).map_err(refused)?
    };
    #[cfg(not(target_os = "linux"))]
    let virtiofsd = {
        let _ = (backend, qemu_img, timeout);
        crate::host::tool("virtiofsd", None).map_err(refused)?
    };
    #[cfg(target_os = "linux")]
    let system = if owned.is_some() {
        false
    } else {
        crate::install::is_system()
    };
    #[cfg(not(target_os = "linux"))]
    let system = crate::install::is_system();
    let mut shares = Vec::with_capacity(directories.len());
    let mut attach = Vec::with_capacity(directories.len());
    for (index, directory) in directories.iter().enumerate() {
        #[cfg(target_os = "linux")]
        let mut share = if let Some(owner) = owned {
            Share::start_owned(
                owner,
                crate::shared_volume::OwnedShareSpec {
                    owner: directory.owner,
                    source: &directory.source,
                    read_only: directory.read_only,
                    guest_uid: directory.guest_uid,
                    guest_gid: directory.guest_gid,
                    virtiofsd: &virtiofsd,
                    timeout,
                },
            )
            .map_err(refused)?
        } else {
            Share::start(
                directory.owner,
                &directory.source,
                directory.read_only,
                directory.guest_uid,
                directory.guest_gid,
                &virtiofsd,
                system,
            )
            .map_err(refused)?
        };
        #[cfg(not(target_os = "linux"))]
        let mut share = Share::start(
            directory.owner,
            &directory.source,
            directory.read_only,
            directory.guest_uid,
            directory.guest_gid,
            &virtiofsd,
            system,
        )
        .map_err(refused)?;
        attach.push(nestlet_vmm::FilesystemAttach {
            socket: share.take_endpoint().map_err(refused)?,
            tag: tag(index),
        });
        shares.push(share);
    }
    Ok((shares, attach))
}

/// `guest` once its volumes and directories are mounted; one that cannot be is stopped, and kept
/// only when that cannot be confirmed.
fn mounted(
    mut guest: Guest,
    volumes: &[VolumeMount],
    directories: &[DirectoryMount],
    remount: bool,
) -> Result<Box<dyn Instance>, BootFailure> {
    let mounting = (|| {
        if !volumes.is_empty() {
            guest_succeeds(&guest, &["/bin/sh", "-c", &mount_script(volumes)])
                .map_err(|status| format!("mount volumes: {}", status.message()))?;
        }
        guest
            .mount_directories(directories, remount)
            .map_err(|error| format!("mount directories: {error}"))
    })();
    let Err(message) = mounting else {
        return Ok(Box::new(guest));
    };
    Err(match guest.stop() {
        Ok(()) => BootFailure {
            message,
            retained: None,
            network_unavailable: false,
        },
        Err(cleanup) => BootFailure {
            message: format!("{message}; cleanup failed: {cleanup}"),
            retained: Some(Box::new(guest)),
            network_unavailable: false,
        },
    })
}

impl QemuRuntime {
    /// A restore resumes a guest that has its directories mounted already.
    fn launch(
        &self,
        disk: &Path,
        Origin { pin, restore }: Origin,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        mounts: Mounts<'_>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let remount = restore.is_some();
        let (shares, filesystems) = serve(
            mounts.directories,
            self.backend.as_ref(),
            &self.qemu_img,
            timeout,
        )?;
        let guest = |workspace, shares| Guest(workspace, self.session.clone(), false, shares);
        let started = Workspace::start_system(SystemWorkspaceConfig {
            backend: faults::backend(self.backend.clone()),
            resources,
            system_disk: disk.to_owned(),
            disk_root: self.disk_root.clone(),
            run_root: Some(self.session.join("run")),
            pin,
            restore,
            network,
            volumes: mounts
                .volumes
                .iter()
                .map(|volume| volume.image.clone())
                .collect(),
            filesystems,
            startup_timeout: timeout,
            shutdown_timeout: faults::shutdown_timeout(SHUTDOWN_TIMEOUT),
        });
        let mut workspace = match started {
            Ok(workspace) => workspace,
            Err(error) => {
                return Err(BootFailure {
                    network_unavailable: error.network_unavailable,
                    message: error.to_string(),
                    retained: error
                        .pending
                        .map(|pending| Box::new(guest(*pending, shares)) as Box<dyn Instance>),
                });
            }
        };
        if let Err(error) = workspace.enable_control(timeout) {
            let message = format!("guest control: {error}");
            return Err(match workspace.stop() {
                Ok(()) => BootFailure {
                    message,
                    retained: None,
                    network_unavailable: false,
                },
                Err(cleanup) => BootFailure {
                    message: format!("{message}; cleanup failed: {cleanup}"),
                    retained: Some(Box::new(guest(workspace, shares))),
                    network_unavailable: false,
                },
            });
        }
        mounted(
            guest(workspace, shares),
            mounts.volumes,
            mounts.directories,
            remount,
        )
    }
}

impl Runtime for QemuRuntime {
    fn kill_processes(&self) -> io::Result<()> {
        kill_processes(&*self.backend)
    }

    fn use_scratch(&mut self, dir: &Path) {
        self.session = dir.to_owned();
    }

    fn adopt(
        &self,
        kept: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
    ) -> io::Result<Box<dyn Instance>> {
        let instance = fs::read_dir(kept)?
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().starts_with("nestlet-"))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "a kept machine has no instance directory",
                )
            })?;
        let config = crate::WorkspaceConfig {
            resources,
            network,
            ..self.host.workspace_config()
        };
        let config = crate::WorkspaceConfig {
            backend: faults::backend(config.backend.clone()),
            shutdown_timeout: faults::shutdown_timeout(config.shutdown_timeout),
            ..config
        };
        Workspace::adopt_stopped(config, &instance.path()).map(|w| {
            Box::new(Guest(w, self.session.clone(), true, Vec::new())) as Box<dyn Instance>
        })
    }

    fn copy_directory(&self, owner: u32, source: &Path, destination: &Path) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(storage) = self
            .backend
            .process_owner()
            .and_then(|process| process.root::<crate::RuntimeStorage>())
        {
            return crate::shared_volume::copy_in_storage(&storage, owner, source, destination);
        }
        copy_as_owner(owner, source, destination, crate::install::is_system())
    }

    fn directories(&self) -> io::Result<()> {
        if !cfg!(target_os = "linux") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "directory mounts need a Linux QEMU host",
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(owner) = self.backend.process_owner() {
            return owner
                .engine_asset(&self.qemu_img.with_file_name("virtiofsd"))
                .map(|_| ());
        }
        crate::host::tool("virtiofsd", None)
            .map(|_| ())
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("directory mounts need virtiofsd: {error}"),
                )
            })
    }

    fn boot_image(
        &self,
        layout: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        kept: Option<&Path>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let gone = |message: String| BootFailure {
            message,
            retained: None,
            network_unavailable: false,
        };
        // A miss boots a preparation guest first; `timeout` bounds only the machine's own boot.
        let prepared = self
            .host
            .prepare(layout)
            .map_err(|error| gone(format!("prepare image: {error}")))?;
        let (shares, filesystems) =
            serve(directories, self.backend.as_ref(), &self.qemu_img, timeout)?;
        let mut config = crate::WorkspaceConfig {
            resources,
            network,
            filesystems,
            startup_timeout: timeout,
            ..self.host.workspace_config()
        };
        let mut disk = prepared.disk().to_owned();
        if let Some(dir) = kept {
            // The overlays back onto links inside the machine's directory, so that neither a
            // cleared cache nor an upgraded guest takes their bases away.
            let link = |from: &Path, label: &str| -> io::Result<PathBuf> {
                let to = dir.join(format!("base-{label}"));
                fs::hard_link(from, &to).or_else(|_| fs::copy(from, &to).map(|_| ()))?;
                Ok(to)
            };
            config.base_image = link(&config.base_image, "root")
                .map_err(|error| gone(format!("keep the root disk: {error}")))?;
            disk = link(prepared.disk(), "image")
                .map_err(|error| gone(format!("keep the image disk: {error}")))?;
            config.run_root = Some(dir.to_owned());
        }
        let config = crate::WorkspaceConfig {
            backend: faults::backend(config.backend.clone()),
            shutdown_timeout: faults::shutdown_timeout(config.shutdown_timeout),
            ..config
        };
        match crate::host::start_workspace(config, &disk) {
            Ok(workspace) => mounted(
                Guest(workspace, self.session.clone(), true, shares),
                &[],
                directories,
                false,
            ),
            Err(error) => Err(BootFailure {
                network_unavailable: error.network_unavailable,
                message: error.to_string(),
                retained: error.pending.map(|w| {
                    Box::new(Guest(*w, self.session.clone(), true, shares)) as Box<dyn Instance>
                }),
            }),
        }
    }

    fn boot_system(
        &self,
        disk: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        volumes: &[VolumeMount],
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.launch(
            disk,
            Origin::default(),
            resources,
            network,
            Mounts {
                volumes,
                directories,
            },
            timeout,
        )
    }

    fn flatten_for_commit(
        &self,
        layout: &Path,
        overlay: &Path,
        base: &Path,
        top: &Path,
    ) -> io::Result<()> {
        let prepared = self
            .host
            .prepare(layout)
            .map_err(|error| io::Error::other(format!("prepare image: {error}")))?;
        for (source, target) in [(prepared.disk(), base), (overlay, top)] {
            let mut command = std::process::Command::new(&self.qemu_img);
            command
                .args(["convert", "-f", "qcow2", "-O", "raw"])
                .arg(source)
                .arg(target);
            let output = nestlet_vmm::spawn_configured(
                self.backend.process_owner(),
                command,
                nestlet_vmm::ProcessRedirect::Null,
                nestlet_vmm::ProcessRedirect::Pipe,
                nestlet_vmm::ProcessRedirect::Pipe,
                &[],
                false,
            )?
            .wait_with_output()?;
            if !output.status.success() {
                return Err(io::Error::other(format!(
                    "qemu-img convert: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
        }
        Ok(())
    }

    fn live_disk_capture(&self) -> bool {
        self.backend.live_disk_capture()
    }

    fn boot_view(
        &self,
        view: Arc<FrozenDisk>,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let path = view.path().to_owned();
        let origin = Origin {
            pin: Some(view),
            restore: None,
        };
        let mounts = Mounts {
            directories,
            ..Mounts::default()
        };
        self.launch(&path, origin, resources, network, mounts, timeout)
    }

    fn memory_checkpoint(&self) -> bool {
        self.backend.memory_checkpoint()
    }

    fn compatibility(&self) -> io::Result<Vec<(String, String)>> {
        self.backend.checkpoint_compatibility()
    }

    fn restore(
        &self,
        view: Arc<FrozenDisk>,
        image: MemoryImage,
        resources: MachineResources,
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let path = view.path().to_owned();
        let origin = Origin {
            pin: Some(view),
            restore: Some(image),
        };
        let mounts = Mounts {
            directories,
            ..Mounts::default()
        };
        self.launch(&path, origin, resources, None, mounts, timeout)
    }
}

/// A booted workspace, the store root its frozen views live in, whether it runs an image, and
/// the daemons that serve its directories. The daemons are the last thing dropped, after the
/// VM, and are released as soon as the VM has exited.
struct Guest(Workspace, PathBuf, bool, Vec<Share>);

impl Guest {
    fn close_shares(&mut self, timeout: Duration) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            let started = std::time::Instant::now();
            let mut failure = None;
            for share in &mut self.3 {
                if let Err(error) = share.stop_owned(timeout.saturating_sub(started.elapsed()))
                    && failure.is_none()
                {
                    failure = Some(error);
                }
            }
            self.3.clear();
            if let Some(error) = failure {
                return Err(error);
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = timeout;
            self.3.clear();
        }
        Ok(())
    }
}

impl Guest {
    /// Mount `directories` by tag. They must all be served; a guest that was restored mounts
    /// them again over the daemons of this run.
    fn mount_directories(
        &mut self,
        directories: &[DirectoryMount],
        remount: bool,
    ) -> Result<(), String> {
        if directories.is_empty() {
            return Ok(());
        }
        for (share, directory) in self.3.iter_mut().zip(directories) {
            if !share.is_alive().map_err(|error| error.to_string())? {
                return Err(format!(
                    "the daemon serving {} is not running",
                    directory.guest_path
                ));
            }
        }
        // An image's file root belongs to the agent, which mounts beneath it itself: a guest
        // path is resolved confined to that root, and nothing of the image is run.
        if self.2 {
            let session = self
                .0
                .foreground_session()
                .map_err(|error| error.to_string())?;
            for (index, directory) in directories.iter().enumerate() {
                session
                    .mount_filesystem(
                        true,
                        &directory.guest_path,
                        &tag(index),
                        directory.read_only,
                        remount,
                    )
                    .map_err(|error| format!("{}: {error}", directory.guest_path))?;
            }
            return Ok(());
        }
        for command in directory_commands(directories, remount) {
            let run = self
                .run(false, command.clone(), DEFAULT_EXEC, DEFAULT_OUTPUT, &NEVER)
                .map_err(|error| format!("`{}`: {error}", command.join(" ")))?;
            if !matches!(run.status, ExitStatus::Code(0)) {
                return Err(format!(
                    "`{}` failed: {:?}: {}",
                    command.join(" "),
                    run.status,
                    String::from_utf8_lossy(&run.stderr.bytes).trim()
                ));
            }
        }
        Ok(())
    }

    /// Runs `argv` in the image's file root when `workspace`, else as guest root.
    fn run(
        &self,
        workspace: bool,
        argv: Vec<String>,
        timeout: Duration,
        max_output: usize,
        cancel: &AtomicBool,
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
        let logs = LogMode::Callbacks {
            stdout: sink(&stdout),
            stderr: sink(&stderr),
        };
        let mut process = if workspace {
            // The image's own environment, directory and user apply.
            self.0.spawn_workspace(
                WorkspaceProcessRequest {
                    argv,
                    cwd: None,
                    env: Vec::new(),
                    user: None,
                    use_proxy: false,
                },
                logs,
                timeout,
            )?
        } else {
            self.0.spawn(
                ProcessRequest {
                    argv,
                    cwd: "/".into(),
                    env: vec![("PATH".into(), GUEST_PATH.into())],
                    use_proxy: false,
                },
                logs,
                timeout,
            )?
        };
        let outcome = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Some(outcome) = process.wait_deadline(left.min(CANCEL_POLL)) {
                break Some(outcome);
            }
            if cancel.load(Ordering::SeqCst) {
                let _ = process.stop(Duration::from_secs(5));
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "the caller went away",
                ));
            }
            if left <= CANCEL_POLL {
                break None;
            }
        };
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
}

impl Instance for Guest {
    fn exec(
        &self,
        argv: Vec<String>,
        timeout: Duration,
        max_output: usize,
        cancel: &AtomicBool,
    ) -> io::Result<Execution> {
        self.run(self.2, argv, timeout, max_output, cancel)
    }

    fn read_file(&self, path: &str, max: u64) -> io::Result<Vec<u8>> {
        let session = self.0.foreground_session()?;
        files::read(&session, self.2, path, max)
    }

    fn write_file(&self, path: &str, mode: u32, data: Vec<u8>) -> io::Result<u64> {
        let session = self.0.foreground_session()?;
        files::write(&session, self.2, path, mode, data)
    }

    fn copy_image_disk(&mut self, to: &Path, timeout: Duration) -> io::Result<()> {
        if !self.2 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the machine does not run an image",
            ));
        }
        // As guest root, outside the image, which need not hold a `sync` of its own.
        let mut process = self.0.spawn(
            ProcessRequest {
                argv: vec!["/agent".into(), "sync".into()],
                cwd: "/".into(),
                env: Vec::new(),
                use_proxy: false,
            },
            LogMode::Ignore,
            timeout,
        )?;
        match process.wait_deadline(timeout) {
            Some(ProcessOutcome::Exited(ExitStatus::Code(0))) => {}
            _ => {
                return Err(io::Error::other(
                    "the guest agent could not flush the disk; rebuild the boot assets with a current agent",
                ));
            }
        }
        self.0.copy_workspace_disk(to, timeout)
    }

    fn shutdown(&mut self, timeout: Duration) -> io::Result<()> {
        let started = std::time::Instant::now();
        self.0.shutdown_graceful(timeout)?;
        self.close_shares(timeout.saturating_sub(started.elapsed()))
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

    fn checkpoint(&mut self, directory: &Path, timeout: Duration) -> io::Result<Checkpoint> {
        self.0.checkpoint(&self.1, directory, timeout)
    }

    fn freeze_stopped(&mut self) -> io::Result<Arc<FrozenDisk>> {
        self.0.freeze_stopped_disk(&self.1)
    }

    fn keep(&mut self) -> io::Result<()> {
        self.0.keep()
    }

    fn restartable(&self) -> bool {
        self.0.can_restart()
    }

    fn restart(&mut self, timeout: Duration) -> io::Result<()> {
        self.0.restart(timeout)
    }

    fn stop(&mut self) -> io::Result<()> {
        self.0.stop()?;
        self.close_shares(Duration::from_secs(3))
    }

    fn running(&mut self) -> bool {
        let running = self.0.is_running().unwrap_or(true);
        if !running {
            self.3.clear();
        }
        running
    }

    fn exited(&mut self) -> bool {
        let exited = matches!(self.0.is_running(), Ok(false));
        if exited {
            self.3.clear();
        }
        exited
    }

    fn lan(&self) -> io::Result<Arc<dyn network::Lan>> {
        network::GuestLan::of(self.0.foreground_session()?)
    }

    fn metrics_session(&self) -> Option<Arc<crate::control::GuestSession>> {
        self.0.foreground_session().ok()
    }

    fn processes(&self) -> io::Result<Arc<dyn ProcessHost>> {
        Ok(Arc::new(process::GuestProcesses {
            session: self.0.foreground_session()?,
            image: self.2,
        }))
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
                request
                    .extensions()
                    .get::<tonic::transport::server::UdsConnectInfo>()
                    .and_then(|info| info.peer_cred)
                    .map(|credentials| credentials.uid())
            })
            .unwrap_or_else(|| rustix::process::geteuid().as_raw());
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

/// A saved disk and memory. Dropping the last handle deletes the files and releases the
/// view and the disk lease, so a restore in progress outlives a removal of its snapshot.
struct Saved {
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
    _lease: DiskLease,
}

impl Drop for Saved {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Saved {
    fn wire(&self) -> wire::Snapshot {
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
        }
    }
}

/// A snapshot name's reservation. Locked from admission to the end of the checkpoint, so a
/// replay waits for the outcome; `None` once that failed, and while it runs.
#[derive(Default)]
struct SnapshotSlot {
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

fn host_seconds() -> i64 {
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
    snapshot_replays: BTreeMap<String, (String, Weak<SnapshotSlot>)>,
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
    /// This host's large transient files (snapshots, run files, build work), in a directory of
    /// its own on the store's file system. Never shared with another host.
    scratch: PathBuf,
    scratch_owner: crate::system_disks::HostScratch,
    registries: Registries,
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

#[derive(Default)]
struct Gate {
    closing: bool,
    boots: usize,
    streams: usize,
}

/// An operation that boots a VM, counted until it ends so that a shutdown waits for it.
struct Boot(Arc<Inner>);

impl Drop for Boot {
    fn drop(&mut self) {
        self.0.gate.lock().unwrap().boots -= 1;
    }
}

/// A producer counted until its task and any delegated blocking work have exited.
struct StreamGuard(Arc<StreamPermit>);

impl Clone for StreamGuard {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

struct StreamPermit(Arc<Inner>);

impl Drop for StreamPermit {
    fn drop(&mut self) {
        self.0.gate.lock().unwrap().streams -= 1;
    }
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

/// A blocked stream producer must not make host shutdown wait indefinitely.
const STREAM_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a shutdown lets an operation that holds a machine run before it ends the host's
/// processes under it.
const BUSY_GRACE: Duration = Duration::from_secs(2);

/// SIGKILL what `backend` spawned. An embedded runtime shares its process with an application,
/// whose own children it must leave alone.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
fn kill_processes(backend: &dyn Backend) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(owner) = backend.process_owner() {
        return owner.kill();
    }
    let killed = kill_children();
    if killed > 0 {
        eprintln!("nestletd: killed {killed} process(es) of busy machines");
    }
    Ok(())
}

/// SIGKILL every child of this process, and return how many: only for a daemon, whose children
/// are all its machines'.
fn kill_children() -> usize {
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    let mut killed = 0;
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        // The fields after the command name, which may itself contain spaces and parentheses.
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let parent = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(1))
            .and_then(|ppid| ppid.parse::<u32>().ok());
        // SAFETY: a plain signal to a child of this process; a reaped pid only yields ESRCH.
        if parent == Some(me) && unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
            killed += 1;
        }
    }
    killed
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

/// A static IPv4 address held by one machine on one bridge; dropping it frees the address.
/// A static IPv4 address held by one machine on one bridge; dropping it frees the address.
struct Reservation {
    held: Arc<Mutex<BTreeSet<(String, Ipv4Addr)>>>,
    key: (String, Ipv4Addr),
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.held.lock().unwrap().remove(&self.key);
    }
}

/// A request's network once validated, before anything is attached.
struct Planned {
    config: Option<NetworkConfig>,
    address: Option<(String, Ipv4Addr)>,
    /// What the guest is told about the NIC.
    lan: Option<network::Plan>,
}

/// The address QEMU's user-mode network gives a guest, which a forward targets.
const NAT_GUEST: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);

/// A free loopback port. The socket is closed on return, so the port is not reserved.
fn loopback_port() -> io::Result<u16> {
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()
        .map(|address| address.port())
}

fn invalid_network(reason: impl std::fmt::Display) -> Status {
    reason::invalid_argument(format!("invalid network: {reason}"))
}

/// The usable host address of a static configuration, after checking all of it.
fn static_ipv4(config: &wire::StaticIpv4) -> Result<Ipv4Addr, Status> {
    let (text, prefix) = config
        .address
        .split_once('/')
        .ok_or_else(|| invalid_network("address must be an IPv4 CIDR such as 192.168.50.10/24"))?;
    let address: Ipv4Addr = text
        .parse()
        .map_err(|_| invalid_network(format!("invalid IPv4 address {text:?}")))?;
    let prefix: u32 = Some(prefix)
        .filter(|prefix| prefix.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|prefix| prefix.parse().ok())
        .filter(|prefix| (1..=30).contains(prefix))
        .ok_or_else(|| invalid_network("prefix must be 1 to 30"))?;
    let mask = u32::MAX << (32 - prefix);
    let network = u32::from(address) & mask;
    let broadcast = network | !mask;
    if address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || u32::from(address) >= 0xf000_0000
    {
        return Err(invalid_network("address is not a unicast address"));
    }
    if u32::from(address) == network {
        return Err(invalid_network("address is the network address"));
    }
    if u32::from(address) == broadcast {
        return Err(invalid_network("address is the broadcast address"));
    }
    let gateway: Ipv4Addr = config
        .gateway
        .parse()
        .map_err(|_| invalid_network(format!("invalid gateway {:?}", config.gateway)))?;
    if gateway == address {
        return Err(invalid_network("gateway equals the address"));
    }
    let gateway = u32::from(gateway);
    if gateway & mask != network || gateway == network || gateway == broadcast {
        return Err(invalid_network("gateway is not an on-link host address"));
    }
    if config.dns.len() > 3 {
        return Err(invalid_network("at most 3 DNS servers"));
    }
    for (index, server) in config.dns.iter().enumerate() {
        if config.dns[..index].contains(server) {
            return Err(invalid_network("DNS servers must be distinct"));
        }
        let server: Ipv4Addr = server
            .parse()
            .map_err(|_| invalid_network(format!("invalid DNS server {server:?}")))?;
        if server.is_unspecified()
            || server.is_loopback()
            || server.is_multicast()
            || server.is_broadcast()
        {
            return Err(invalid_network(format!("unusable DNS server {server}")));
        }
    }
    Ok(address)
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

/// Whether the host offers user-mode NAT, and why not when it does not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Nat {
    Available,
    /// `"nat": false` in the host configuration.
    Forbidden,
    /// Allowed, but the `passt` that serves it is not installed.
    NoPasst,
}

impl Nat {
    fn refusal(self) -> &'static str {
        match self {
            Nat::Available => unreachable!("an available NAT refuses nothing"),
            Nat::Forbidden => {
                "nat network is forbidden by this host: remove \"nat\": false from host.json"
            }
            Nat::NoPasst => {
                "nat network needs passt, which this host does not have: install the passt package"
            }
        }
    }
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
    #[cfg(test)]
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
        Self::new_with_scratch(
            runtime,
            store,
            volumes,
            images,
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
        max_machines: usize,
        grace: Duration,
    ) -> io::Result<Self> {
        let owner = crate::system_disks::HostScratch::open_volatile(store.root())?;
        Self::new_with_scratch(
            runtime,
            store,
            volumes,
            images,
            ServiceLimits {
                bridges: Vec::new(),
                max_machines,
                grace,
            },
            owner,
            true,
        )
    }

    fn new_with_scratch(
        mut runtime: Box<dyn Runtime>,
        store: SystemDiskStore,
        volumes: VolumeStore,
        images: ImageCatalog,
        limits: ServiceLimits,
        owner: crate::system_disks::HostScratch,
        ephemeral: bool,
    ) -> io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let ServiceLimits {
            bridges,
            max_machines,
            grace,
        } = limits;
        let scratch = owner.dir().to_owned();
        runtime.use_scratch(&scratch);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(scratch.join("snapshots"))?;
        Ok(Self {
            inner: Some(Arc::new(Inner {
                runtime,
                store,
                volumes: Arc::new(volumes),
                images,
                scratch,
                scratch_owner: owner,
                registries: Registries::new(&[])?,
                build: None,
                build_turn: Mutex::new(()),
                pulls: AtomicUsize::new(0),
                pull_turns: Mutex::default(),
                bridges,
                default_bridge: None,
                nat: Nat::Forbidden,
                tcp_forward: false,
                guest_statistics: false,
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
}

pub(crate) fn status_of(error: io::Error) -> Status {
    if matches!(error.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)) {
        return reason::from_io(Code::ResourceExhausted, &error);
    }
    use io::ErrorKind::*;
    let code = match error.kind() {
        NotFound => Code::NotFound,
        InvalidInput => Code::InvalidArgument,
        AlreadyExists => Code::AlreadyExists,
        TimedOut => Code::DeadlineExceeded,
        PermissionDenied => Code::PermissionDenied,
        Interrupted => Code::Cancelled,
        WouldBlock | InvalidData | ResourceBusy | Unsupported => Code::FailedPrecondition,
        StorageFull | FileTooLarge => Code::ResourceExhausted,
        ConnectionAborted | BrokenPipe => Code::Unavailable,
        _ => Code::Internal,
    };
    reason::from_io(code, &error)
}

/// The failures of a pull that name no reason of their own: the registry refused or lacks the image.
fn pull_status(error: io::Error, registry: &str) -> Status {
    let (code, failure) = match error.kind() {
        io::ErrorKind::PermissionDenied => (Code::PermissionDenied, ErrorReason::RegistryDenied),
        io::ErrorKind::NotFound => (Code::NotFound, ErrorReason::ImageNotFoundInRegistry),
        _ => return status_of(error),
    };
    reason::from_io_or(code, failure, &[("registry", registry)], &error)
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

fn image(info: &ImageInfo, host_id: &str) -> wire::Image {
    wire::Image {
        host_id: host_id.to_owned(),
        digest: info.digest.clone(),
        tags: info.tags.clone(),
        size_bytes: info.size_bytes,
        create_time: (info.created_unix_ms != 0).then(|| timestamp(info.created_unix_ms)),
        os: info.os.clone(),
        architecture: info.architecture.clone(),
    }
}

/// Removes a staged upload however the request ends.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Sends what `save` writes as stream chunks of at most 1 MiB, in order.
struct ChunkWriter {
    sender: tokio::sync::mpsc::Sender<Result<wire::SaveImageResponse, Status>>,
    buffer: Vec<u8>,
    shutdown: tokio::sync::watch::Receiver<bool>,
    runtime: tokio::runtime::Handle,
}

const IMAGE_CHUNK: usize = 1 << 20;

impl ChunkWriter {
    fn send(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.buffer);
        let part = wire::save_image_response::Part::Data(data);
        self.runtime
            .block_on(send_stream(
                &self.sender,
                Ok(wire::SaveImageResponse { part: Some(part) }),
                &mut self.shutdown,
            ))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the caller or host went away"))
    }
}

impl io::Write for ChunkWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= IMAGE_CHUNK {
            self.send()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send()
    }
}

impl Inner {
    /// The reference a caller named, after checking that a handle came from this host.
    fn image_reference(&self, image: Option<wire::ImageRef>) -> Result<String, Status> {
        let image =
            image.ok_or_else(|| reason::invalid_argument("an image reference is required"))?;
        if !image.host_id.is_empty() && image.host_id != self.images.host_id() {
            return Err(reason::not_found("unknown image"));
        }
        Ok(image.reference)
    }

    /// Pull `reference` into the catalog under the registry policy and the pull limits. A tag
    /// reference is stored under its canonical tag, a digest reference untagged.
    async fn fetch(
        self: &Arc<Self>,
        reference: &Reference,
        platform: Option<&str>,
    ) -> Result<ImageInfo, Status> {
        /// Staging directory of a pull, removed when the pull ends or its caller goes away.
        struct Staging(PathBuf);
        impl Drop for Staging {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        /// One of the few pulls allowed at once.
        struct PullSlot(Arc<Inner>);
        impl Drop for PullSlot {
            fn drop(&mut self) {
                self.0.pulls.fetch_sub(1, Ordering::SeqCst);
            }
        }
        const MAX_PULLS: usize = 2;
        if self.registries.names().is_empty() {
            return Err(reason::failed_precondition(
                "this host has no registries configured",
            ));
        }
        if self.pulls.fetch_add(1, Ordering::SeqCst) >= MAX_PULLS {
            self.pulls.fetch_sub(1, Ordering::SeqCst);
            return Err(reason::resource_exhausted("too many pulls in progress"));
        }
        let _slot = PullSlot(self.clone());
        let staging = Staging(self.images.staging_layout().map_err(status_of)?);
        let limits = PullLimits {
            max_bytes: self.images.limits().max_archive_bytes,
        };
        let name = format!(
            "{}/{}:{}",
            reference.registry,
            reference.repository,
            reference.target_text()
        );
        eprintln!("nestletd: pulling {name}");
        let pulled = pull_layout(&self.registries, reference, platform, &staging.0, limits)
            .await
            .map_err(|error| pull_status(error, &reference.registry));
        if let Err(status) = &pulled {
            eprintln!("nestletd: pull of {name} failed: {}", status.message());
        }
        pulled?;
        let (inner, path, tag) = (self.clone(), staging.0.clone(), reference.tag_name());
        let info = blocking(move || {
            inner
                .images
                .import_layout(&path, tag.as_deref(), crate::Actor::Registry)
                .map_err(status_of)
        })
        .await?
        .into_inner();
        eprintln!("nestletd: pulled {name} as {}", info.digest);
        Ok(info)
    }

    /// Make sure the catalog holds a reference a machine is about to start from, pulling it when
    /// it is missing and the host permits. Concurrent starts of one reference share one pull: they
    /// take turns on its lock and the later ones find the image the first pulled.
    async fn ensure_image(self: &Arc<Self>, text: &str) -> Result<(), Status> {
        // An image ID names catalog content only; with pulling off the catalog is all there is.
        if text.starts_with("sha256:") || self.registries.names().is_empty() {
            return Ok(());
        }
        let reference = Reference::parse(text).map_err(status_of)?;
        let present = || {
            let (inner, text) = (self.clone(), text.to_owned());
            blocking(move || inner.images.contains(&text).map_err(status_of))
        };
        if present().await?.into_inner() {
            return Ok(());
        }
        let key = reference.tag_name().unwrap_or_else(|| {
            format!(
                "{}/{}@{}",
                reference.registry,
                reference.repository,
                reference.target_text()
            )
        });
        // The entry goes when the last holder leaves, so the map holds only references in flight.
        struct Turn {
            inner: Arc<Inner>,
            key: String,
            lock: Arc<tokio::sync::Mutex<()>>,
        }
        impl Drop for Turn {
            fn drop(&mut self) {
                let mut turns = self.inner.pull_turns.lock().unwrap();
                if Arc::strong_count(&self.lock) == 2 {
                    turns.remove(&self.key);
                }
            }
        }
        let lock = self
            .pull_turns
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let turn = Turn {
            inner: self.clone(),
            key,
            lock,
        };
        let _held = turn.lock.clone().lock_owned().await;
        if present().await?.into_inner() {
            return Ok(());
        }
        self.fetch(&reference, None).await.map(|_| ())
    }

    fn image_message(&self, info: &ImageInfo) -> wire::Image {
        image(info, self.images.host_id())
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

    /// A NIC on `bridge` with a fresh MAC and this host's TAP source.
    fn attach(&self, bridge: &str) -> Result<NetworkConfig, Status> {
        let mut attachment = crate::BridgeAttachment::new(bridge).map_err(status_of)?;
        attachment.tap_source = self.tap_source;
        Ok(NetworkConfig {
            bridge: Some(attachment),
            ..NetworkConfig::default()
        })
    }

    /// Validate a request's network without attaching or reserving anything: exclusivity,
    /// bridge resolution, approval, addressing, then NAT.
    fn network(
        &self,
        bridge: Option<&wire::BridgeNetwork>,
        nat: Option<&wire::NatNetwork>,
    ) -> Result<Planned, Status> {
        let (name, addressing) = match (bridge, nat) {
            (None, None) => {
                return Ok(Planned {
                    config: None,
                    address: None,
                    lan: None,
                });
            }
            (Some(_), Some(_)) => {
                return Err(reason::invalid_argument(
                    "network and nat are mutually exclusive",
                ));
            }
            (None, Some(_)) if self.nat == Nat::Available => {
                return Ok(Planned {
                    config: Some(NetworkConfig::default()),
                    address: None,
                    lan: Some(network::Plan {
                        mode: network::Mode::Nat,
                        mac: nestlet_vmm::USER_NETWORK_MAC.to_owned(),
                        request: ConfigureLanRequest {
                            mac: nestlet_vmm::USER_NETWORK_MAC.to_owned(),
                            addressing: Some(lan_request::Addressing::Dhcp(DhcpLan {})),
                        },
                    }),
                });
            }
            (None, Some(_)) => {
                return Err(reason::status(
                    Code::FailedPrecondition,
                    ErrorReason::NetworkUnavailable,
                    self.nat.refusal(),
                    &[],
                ));
            }
            (Some(bridge), None) => (&bridge.bridge, bridge.addressing.as_ref()),
        };
        let name = match (name.as_str(), &self.default_bridge) {
            ("", Some(default)) => default,
            ("", None) => {
                return Err(reason::status(
                    Code::FailedPrecondition,
                    ErrorReason::NetworkUnavailable,
                    "no default bridge is configured",
                    &[],
                ));
            }
            _ => name,
        };
        if !self.bridges.contains(name) {
            return Err(reason::status(
                Code::InvalidArgument,
                ErrorReason::BridgeNotApproved,
                format!("bridge is not approved: {name}"),
                &[("bridge", name)],
            ));
        }
        let (address, mode, addressing) = match addressing {
            Some(wire::bridge_network::Addressing::Dhcp(_)) => (
                None,
                network::Mode::Dhcp,
                lan_request::Addressing::Dhcp(DhcpLan {}),
            ),
            Some(wire::bridge_network::Addressing::StaticIpv4(config)) => (
                Some((name.clone(), static_ipv4(config)?)),
                network::Mode::Static,
                lan_request::Addressing::StaticIpv4(StaticLan {
                    address: config.address.clone(),
                    gateway: config.gateway.clone(),
                    dns: config.dns.clone(),
                }),
            ),
            None => {
                return Err(invalid_network(
                    "choose exactly one of dhcp and static_ipv4",
                ));
            }
        };
        let config = self.attach(name)?;
        let mac = config
            .bridge
            .as_ref()
            .map(crate::BridgeAttachment::mac_string)
            .unwrap_or_default();
        Ok(Planned {
            config: Some(config),
            address,
            lan: Some(network::Plan {
                mode,
                request: ConfigureLanRequest {
                    mac: mac.clone(),
                    addressing: Some(addressing),
                },
                mac,
            }),
        })
    }

    /// Hold `address` for a machine, or FAILED_PRECONDITION when another machine has it.
    fn reserve(&self, address: Option<(String, Ipv4Addr)>) -> Result<Option<Reservation>, Status> {
        let Some(key) = address else {
            return Ok(None);
        };
        if !self.addresses.lock().unwrap().insert(key.clone()) {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::AddressInUse,
                format!("address already in use: {} on {}", key.1, key.0),
                &[("address", &key.1.to_string()), ("bridge", &key.0)],
            ));
        }
        Ok(Some(Reservation {
            held: self.addresses.clone(),
            key,
        }))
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

    /// The guest port of a valid forward request, checked before anything is reserved.
    fn forward_request(&self, request: &wire::CreateMachineRequest) -> Result<Option<u16>, Status> {
        if request.guest_tcp_port == 0 {
            return Ok(None);
        }
        if request.network.is_some() {
            return Err(reason::invalid_argument(
                "guest_tcp_port cannot be combined with a bridge network; it needs nat",
            ));
        }
        if request.nat.is_none() {
            return Err(reason::invalid_argument("guest_tcp_port requires nat"));
        }
        let port = u16::try_from(request.guest_tcp_port)
            .map_err(|_| reason::invalid_argument("guest_tcp_port must be 1-65535"))?;
        if !self.tcp_forward {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::UnsupportedCapability,
                "unsupported capability: tcp_forward",
                &[("capability", "tcp_forward")],
            ));
        }
        Ok(Some(port))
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
        if request.disk_id.is_empty() == request.image.is_none() {
            return Err(reason::invalid_argument(
                "exactly one of disk_id and image (a catalog reference) is required",
            ));
        }
        let ownership = wire::OwnershipMode::try_from(request.ownership_mode)
            .map_err(|_| reason::invalid_argument("unknown ownership_mode"))?;
        if self.ephemeral && ownership == wire::OwnershipMode::Detached {
            return Err(reason::invalid_argument(
                "detached machines are not available in an ephemeral runtime",
            ));
        }
        let imaged = request.image.is_some();
        if imaged && request.network.is_some() {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::UnsupportedForImageMachines,
                "unsupported for image machines: bridge network",
                &[("action", "started with a bridge network")],
            ));
        }
        let forward = self.forward_request(&request)?;
        let image = match &request.image {
            Some(image) => Some(self.image_reference(Some(image.clone()))?),
            None => None,
        };
        // Absent selects the documented default; an explicit zero reaches validate and is rejected.
        let resources = MachineResources {
            cpus: request.cpus.unwrap_or(1),
            memory_mib: request.memory_mib.unwrap_or(512),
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
        // A request seen before returns its machine even if the tag, the disk or the volume it
        // named has changed or gone since: the replay pins what the first run resolved.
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
        // The pin fixes the digest the machine runs, even if a tag moves meanwhile.
        let image_reference = image.clone().unwrap_or_default();
        let pin = match image {
            Some(reference) => {
                // A missing image is pulled here, after every check the request can fail and a
                // replay can return; this thread is a blocking one, so it may wait on the pull.
                tokio::runtime::Handle::current().block_on(self.ensure_image(&reference))?;
                Some(self.images.pin(&reference).map_err(status_of)?)
            }
            None => None,
        };
        let slot = Slot::new(
            caller.0,
            request.name.clone(),
            request.disk_id.clone(),
            (
                pin.as_ref()
                    .map(|pin| pin.digest().to_owned())
                    .unwrap_or_default(),
                image_reference,
            ),
            Some(&planned),
            resources,
            false,
            self.grace,
        )
        .map_err(status_of)?;
        if ownership == wire::OwnershipMode::Lease {
            slot.lease.enable(self.grace);
        }
        if ownership == wire::OwnershipMode::Detached {
            slot.detached.store(true, Ordering::Relaxed);
        }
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
        let lease = if pin.is_some() {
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
                request.encode_to_vec(),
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
        let booted = match (&pin, &lease) {
            (Some(pin), _) => self.runtime.boot_image(
                pin.layout(),
                resources,
                planned.config,
                &directories,
                record.as_ref().map(KeptMachine::dir),
                timeout,
            ),
            (None, Some(lease)) => self.runtime.boot_system(
                lease.path(),
                resources,
                planned.config,
                &[],
                &directories,
                timeout,
            ),
            (None, None) => unreachable!("a start has an image or a disk"),
        }
        .map_err(|failure| Failed {
            status: boot_status(failure.message, failure.network_unavailable),
            retained: failure.retained,
        })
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
                    // A kept machine has its own copy of the image disk.
                    _image: pin.filter(|_| record.is_none()),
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
        let planned = self.network(request.network.as_ref(), request.nat.as_ref())?;
        let mut registry = self.registry.lock().unwrap();
        let source = resolve(&registry, &request.source, caller)?;
        source.require_system_disk("forked")?;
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
            Default::default(),
            Some(&planned),
            shape,
            true,
            self.grace,
        )
        .map_err(status_of)?;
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
        let lease = match self.store.lease(&source.disk_id) {
            Ok(lease) => lease,
            Err(error) => {
                discard();
                return Err(status_of(error));
            }
        };
        // What the child mounts is held from here on, whatever becomes of the boot.
        let mut mounted = Mounted::default();
        let forked = self
            .fork_child(
                caller,
                &source,
                shape,
                planned.config,
                request.volume_mode,
                &mut mounted,
                timeout,
            )
            .and_then(|instance| settled(&slot, instance, DEFAULT_NETWORK));
        match forked {
            Ok(instance) => {
                *owned = Resources {
                    instance: Some(instance),
                    mounts: mounted.sources,
                    address,
                    _lease: Some(lease),
                    ..Resources::default()
                };
                *slot.mounts.lock().unwrap() = mounted.mounts;
                slot.set(MachineState::Running, String::new());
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
                    _lease: Some(lease),
                    ..Resources::default()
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

    /// Freeze the source's disk, then boot a child from it twice: first without a network to
    /// give it a new identity, then for real. The source is locked only while it is frozen.
    /// What a checkpoint of a machine with `mounts` (backed by `sources`) refers to, as asked
    /// by `mode`: the same live directories, or independent copies of their contents now.
    /// A machine without mounts needs no mode.
    fn derive_mounts(
        &self,
        owner: u32,
        mounts: &[wire::Mount],
        sources: &[MountSource],
        mode: i32,
    ) -> Result<Mounted, Status> {
        if mounts.is_empty() {
            return Ok(Mounted::default());
        }
        let sources = match wire::VolumeCheckpointMode::try_from(mode) {
            Ok(wire::VolumeCheckpointMode::Shared) => sources.to_vec(),
            Ok(wire::VolumeCheckpointMode::Copy) => self.copy_sources(owner, sources)?,
            _ => {
                return Err(reason::invalid_argument(
                    "volume_mode is required: the machine has directory mounts, which a checkpoint shares live or copies",
                ));
            }
        };
        Ok(Mounted {
            mounts: mounts.to_vec(),
            sources,
        })
    }

    /// Independent copies of `sources`, made as `owner`: a physical traversal that is neither
    /// atomic nor synchronized with the guest. A failure leaves no copy behind.
    fn copy_sources(
        &self,
        owner: u32,
        sources: &[MountSource],
    ) -> Result<Vec<MountSource>, Status> {
        let mut copies = Vec::with_capacity(sources.len());
        for source in sources {
            let path = self.volumes.allocate_copy(owner).map_err(status_of)?;
            // Dropping it on a failed copy removes it.
            let copy = CopyDir {
                store: self.volumes.clone(),
                owner,
                path,
            };
            self.runtime
                .copy_directory(owner, source.path(), &copy.path)
                .map_err(status_of)?;
            copies.push(MountSource::Copy(Arc::new(copy)));
        }
        Ok(copies)
    }

    #[allow(clippy::too_many_arguments)]
    fn fork_child(
        &self,
        caller: Caller,
        source: &Slot,
        shape: MachineResources,
        network: Option<NetworkConfig>,
        volume_mode: i32,
        mounted: &mut Mounted,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, Failed> {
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
            guest_succeeds(&**instance, &["sync"])?;
            // Before anything is frozen: a missing mode or a failed copy ends the fork here.
            let source_mounts = source.mounts.lock().unwrap().clone();
            *mounted = self.derive_mounts(caller.0, &source_mounts, &owned.mounts, volume_mode)?;
            let instance = owned
                .instance
                .as_mut()
                .expect("a running machine has its instance");
            let view = instance.capture(timeout).map_err(status_of)?;
            source.frozen.store(true, Ordering::SeqCst);
            view
        };
        let boot = |failure: BootFailure| Failed {
            status: boot_status(failure.message, failure.network_unavailable),
            retained: failure.retained,
        };
        let directories = directories_of(caller.0, &mounted.mounts, &mounted.sources);
        let mut first = self
            .runtime
            .boot_view(view, shape, None, &directories, timeout)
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
            .boot_view(reset, shape, network, &directories, timeout)
            .map_err(boot)
    }

    fn checkpoints_available(&self) -> Result<(), Status> {
        (self.runtime.memory_checkpoint() && self.runtime.live_disk_capture())
            .then_some(())
            .ok_or_else(|| {
                reason::failed_precondition("memory checkpoints are unavailable on this host")
            })
    }

    /// The finished snapshot called `name`; a non-empty `id` must be the one it was issued for.
    fn snapshot_ready(&self, caller: Caller, name: &str, id: &str) -> Result<Arc<Saved>, Status> {
        let saved = self
            .registry
            .lock()
            .unwrap()
            .snapshots
            .get(&scoped(caller, name))
            .and_then(|slot| (*slot.saved.try_lock().ok()?).clone())
            .ok_or_else(|| reason::not_found("unknown snapshot"))?;
        if !id.is_empty() && saved.id != id {
            return Err(reason::not_found(
                "the snapshot handle is stale: it was removed and taken again",
            ));
        }
        Ok(saved)
    }

    /// Reserve a snapshot name, or return the snapshot a request_id seen before created.
    fn admit_snapshot(
        &self,
        registry: &mut Registry,
        slot: &Arc<SnapshotSlot>,
        name: &str,
        request_id: &str,
        fingerprint: String,
    ) -> Result<Option<Arc<SnapshotSlot>>, Status> {
        if let Some((previous, original)) = registry.snapshot_replays.get(request_id) {
            if *previous != fingerprint {
                return Err(reason::already_exists(
                    "request_id was used with different input",
                ));
            }
            return original.upgrade().map(Some).ok_or_else(|| {
                reason::failed_precondition("the snapshot of this request is not retained")
            });
        }
        if registry.snapshots.contains_key(name) {
            return Err(reason::already_exists("snapshot name is in use"));
        }
        registry.snapshots.insert(name.to_owned(), slot.clone());
        registry
            .snapshot_replays
            .insert(request_id.to_owned(), (fingerprint, Arc::downgrade(slot)));
        registry
            .snapshot_replay_order
            .push_back(request_id.to_owned());
        if registry.snapshot_replay_order.len() > RETAINED {
            let oldest = registry.snapshot_replay_order.pop_front().unwrap();
            registry.snapshot_replays.remove(&oldest);
        }
        Ok(None)
    }

    fn discard_snapshot(&self, name: &str, request_id: &str) {
        let mut registry = self.registry.lock().unwrap();
        registry.snapshots.remove(name);
        registry.snapshot_replays.remove(request_id);
        registry.snapshot_replay_order.retain(|id| id != request_id);
    }

    fn snapshot(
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
        self.checkpoints_available()?;
        let mut registry = self.registry.lock().unwrap();
        let source = resolve(&registry, &request.source, caller)?;
        source.require_system_disk("snapshotted")?;
        let slot = Arc::new(SnapshotSlot::default());
        // Held from reservation to the end of the checkpoint, so a replay waits for it.
        let mut saved = slot.saved.lock().unwrap();
        // The source is part of the input by identity, so a name that moved is a new request.
        let fingerprint = format!(
            "snapshot {} {:?}",
            source.id,
            wire::CreateSnapshotRequest {
                source: String::new(),
                ..request.clone()
            }
        );
        let admitted = self.admit_snapshot(
            &mut registry,
            &slot,
            &scoped(caller, &request.name),
            &scoped(caller, &request.request_id),
            fingerprint,
        )?;
        drop(registry);
        if let Some(original) = admitted {
            drop(saved);
            let original = original.saved.lock().unwrap();
            return original
                .as_ref()
                .map(|saved| saved.wire())
                .ok_or_else(|| reason::aborted("the original snapshot of this request failed"));
        }
        match self.save(&source, &request, timeout) {
            Ok(done) => {
                let snapshot = done.wire();
                *saved = Some(Arc::new(done));
                Ok(snapshot)
            }
            Err(status) => {
                drop(saved);
                self.discard_snapshot(
                    &scoped(caller, &request.name),
                    &scoped(caller, &request.request_id),
                );
                Err(status)
            }
        }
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
        let lease = self.store.lease(&source.disk_id).map_err(status_of)?;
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
            disk_id: if source.derived {
                String::new()
            } else {
                source.disk_id.clone()
            },
            base_disk: source.disk_id.clone(),
            created_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as i64),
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

    fn remove_snapshot(
        &self,
        caller: Caller,
        reference: wire::DeleteSnapshotRequest,
    ) -> Result<wire::Snapshot, Status> {
        let saved = self.snapshot_ready(caller, &reference.name, &reference.id)?;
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

    fn restore(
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
        let saved = self.snapshot_ready(caller, &request.snapshot, &request.snapshot_id)?;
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
        let lease = match self.store.lease(&saved.base_disk) {
            Ok(lease) => lease,
            Err(error) => {
                discard();
                return Err(status_of(error));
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
                    _lease: Some(lease),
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
                    _lease: Some(lease),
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

    fn enter_stream(self: &Arc<Self>) -> Result<StreamGuard, Status> {
        let mut gate = self.gate.lock().unwrap();
        if gate.closing {
            return Err(reason::unavailable("the host is shutting down"));
        }
        gate.streams += 1;
        Ok(StreamGuard(Arc::new(StreamPermit(self.clone()))))
    }

    /// Take part in a boot, unless the host is shutting down.
    fn enter(self: &Arc<Self>) -> Result<Boot, Status> {
        let mut gate = self.gate.lock().unwrap();
        if gate.closing {
            return Err(reason::unavailable("the host is shutting down"));
        }
        gate.boots += 1;
        Ok(Boot(self.clone()))
    }

    fn shutdown(&self, abort: &AtomicBool) -> Result<(), String> {
        {
            let mut gate = self.gate.lock().unwrap();
            gate.closing = true;
            self.stream_shutdown.send_replace(true);
        }
        let stream_deadline = Instant::now() + STREAM_SHUTDOWN_TIMEOUT;
        let mut busy_since: Option<Instant> = None;
        let mut forced = false;
        // A machine that should have been kept was destroyed instead.
        let mut unkept = false;
        loop {
            let aborted = abort.load(Ordering::SeqCst);
            let slots: Vec<_> = self
                .registry
                .lock()
                .unwrap()
                .machines
                .values()
                .cloned()
                .collect();
            let (mut pending, mut busy) = (0, 0);
            for slot in slots {
                match slot.resources.try_lock() {
                    Ok(mut owned) => {
                        if matches!(
                            slot.state(),
                            MachineState::Unspecified | MachineState::Destroyed
                        ) {
                            continue;
                        }
                        if self.keep_locked(&slot, &mut owned) {
                            continue;
                        }
                        unkept |= slot.kept.lock().unwrap().is_some();
                        self.destroy_locked(&slot, &mut owned);
                        if slot.state() != MachineState::Destroyed {
                            eprintln!(
                                "nestletd: machine {} is not destroyed ({:?}), retrying",
                                slot.id,
                                slot.state()
                            );
                            pending += 1;
                        }
                    }
                    Err(std::sync::TryLockError::WouldBlock) => busy += 1,
                    Err(std::sync::TryLockError::Poisoned(_)) => pending += 1,
                }
            }
            let (boots, streams) = {
                let gate = self.gate.lock().unwrap();
                (gate.boots, gate.streams)
            };
            if streams > 0 && Instant::now() >= stream_deadline {
                return Err("stream producer cleanup could not be confirmed".into());
            }
            if pending + busy == 0 && boots == 0 && streams == 0 {
                return if forced {
                    Err("processes were killed after the bound or a second signal".into())
                } else if unkept {
                    Err(
                        "a machine that should be kept did not power off in time and was destroyed"
                            .into(),
                    )
                } else {
                    Ok(())
                };
            }
            // Machines that could be locked are done by now. A boot is cut short at once; what
            // else holds a machine (a command) gets a moment. Either is ended by ending its VM,
            // which its own failure path then cleans up.
            let stuck = boots > 0
                || busy > 0 && busy_since.get_or_insert_with(Instant::now).elapsed() >= BUSY_GRACE;
            if busy == 0 {
                busy_since = None;
            }
            if stuck || aborted {
                self.runtime
                    .kill_processes()
                    .map_err(|e| format!("end the processes of busy machines: {e}"))?;
                forced |= aborted;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Hand a registered machine to the next host: power its guest off, release its VM and
    /// leave its disks. `false` when it cannot be kept (the caller destroys it), which includes
    /// a guest that does not power off within [`KEEP_TIMEOUT`].
    fn keep_locked(&self, slot: &Slot, owned: &mut Resources) -> bool {
        if slot.kept.lock().unwrap().is_none() {
            return false;
        }
        let state = slot.state();
        if state == MachineState::Running {
            let Some(instance) = owned.instance.as_mut() else {
                return false;
            };
            let gone = instance.exited();
            if slot.close_processes(gone).is_err() {
                return false;
            }
            if !gone && let Err(error) = instance.shutdown(KEEP_TIMEOUT) {
                eprintln!("nestletd: machine {} did not power off: {error}", slot.id);
                return false;
            }
            slot.release_stopped(owned);
            slot.set(MachineState::Stopped, String::new());
        } else if state != MachineState::Stopped {
            return false;
        }
        let Some(instance) = owned.instance.as_mut() else {
            return false;
        };
        if let Err(error) = instance.keep() {
            eprintln!("nestletd: machine {} cannot be kept: {error}", slot.id);
            return false;
        }
        // The files are the next host's now: dropping the record releases its lock.
        slot.kept.lock().unwrap().take();
        slot.set(MachineState::Destroyed, String::new());
        true
    }

    /// List again the machines an earlier host kept, as stopped machines. One whose files are
    /// damaged is removed; one this host cannot offer (its network is no longer allowed) is
    /// left where it is. Neither stops the host.
    fn adopt_kept(self: &Arc<Self>) {
        let Some(store) = &self.kept else { return };
        let found = match store.recover() {
            Ok(found) => found,
            Err(error) => {
                eprintln!("nestletd: cannot read the kept machines: {error}");
                return;
            }
        };
        for machine in found {
            let id = machine.machine.id().to_owned();
            match self.adopt_one(machine) {
                Ok(()) => {}
                Err((reason, damaged, machine)) => {
                    eprintln!("nestletd: machine {id} is not restored: {reason}");
                    if damaged && let Err(error) = machine.remove() {
                        eprintln!("nestletd: machine {id}: {error}");
                    }
                }
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn adopt_one(self: &Arc<Self>, found: Adoptable) -> Result<(), (String, bool, KeptMachine)> {
        let Adoptable {
            machine,
            name,
            request,
            image_reference,
            image_digest,
            owner,
        } = found;
        let request = match wire::CreateMachineRequest::decode(request.as_slice()) {
            Ok(request) => request,
            Err(error) => {
                return Err((
                    format!("its definition is unreadable: {error}"),
                    true,
                    machine,
                ));
            }
        };
        let resources = MachineResources {
            cpus: request.cpus.unwrap_or(1),
            memory_mib: request.memory_mib.unwrap_or(512),
        };
        let mut planned = match self.network(request.network.as_ref(), request.nat.as_ref()) {
            Ok(planned) => planned,
            Err(status) => return Err((status.message().to_owned(), false, machine)),
        };
        planned.lan = None;
        // The loopback port of a forward is chosen again: the old one may be taken.
        let mut endpoint = None;
        if request.guest_tcp_port != 0 {
            let chosen = loopback_port().ok().zip(planned.config.as_mut());
            let Some((port, config)) = chosen else {
                return Err((
                    "no loopback port for its forward".to_owned(),
                    false,
                    machine,
                ));
            };
            config.forwards = vec![TcpForward {
                host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
                guest: SocketAddrV4::new(NAT_GUEST, request.guest_tcp_port as u16),
            }];
            endpoint = Some(wire::TcpEndpoint {
                address: Ipv4Addr::LOCALHOST.to_string(),
                port: port.into(),
                guest_tcp_port: request.guest_tcp_port,
            });
        }
        let instance = match self
            .runtime
            .adopt(machine.dir(), resources, planned.config.clone())
        {
            Ok(instance) => instance,
            Err(error) => {
                let damaged = matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                );
                return Err((error.to_string(), damaged, machine));
            }
        };
        let slot = match Slot::new(
            owner,
            name,
            String::new(),
            (image_digest, image_reference),
            Some(&planned),
            resources,
            false,
            self.grace,
        ) {
            Ok(slot) => slot,
            Err(error) => return Err((error.to_string(), false, machine)),
        };
        // The machine keeps the identity it had.
        let mut slot = slot;
        Arc::get_mut(&mut slot)
            .expect("a new slot is not shared")
            .id = machine.id().to_owned();
        slot.detached.store(true, Ordering::Relaxed);
        *slot.resources.lock().unwrap() = Resources {
            instance: Some(instance),
            ..Resources::default()
        };
        *slot.forward.lock().unwrap() = endpoint;
        *slot.kept.lock().unwrap() = Some(machine);
        slot.set(MachineState::Stopped, String::new());
        Slot::watch(&slot);
        self.registry
            .lock()
            .unwrap()
            .machines
            .insert(slot.id.clone(), slot);
        Ok(())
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

// The requests that name an image carry the same two fields as the `ImageRef` nested in others.
macro_rules! image_ref_from {
    ($($request:ty),*) => {$(
        impl From<$request> for wire::ImageRef {
            fn from(request: $request) -> Self {
                Self { host_id: request.host_id, reference: request.reference }
            }
        }
    )*};
}
image_ref_from!(
    wire::SaveImageRequest,
    wire::InspectImageRequest,
    wire::RemoveImageRequest
);

impl Service {
    pub(crate) async fn load_image_stream<S>(
        &self,
        caller: Caller,
        mut stream: S,
    ) -> Result<Response<wire::Image>, Status>
    where
        S: Stream<Item = Result<wire::LoadImageRequest, Status>> + Unpin + Send,
    {
        use wire::load_image_request::Part;
        let inner = self.inner()?;
        let tag = match stream
            .next()
            .await
            .transpose()
            .map_err(reason::ensure)?
            .and_then(|chunk| chunk.part)
        {
            Some(Part::Header(header)) => header.tag,
            _ => {
                return Err(reason::invalid_argument(
                    "the first message must be the header",
                ));
            }
        };
        let path = inner.images.staging_file().map_err(status_of)?;
        let _staged = Staged(path.clone());
        let max = inner.images.limits().max_archive_bytes;
        let mut file = Some(std::fs::File::create(&path).map_err(status_of)?);
        let mut written = 0u64;
        while let Some(chunk) = stream.next().await.transpose().map_err(reason::ensure)? {
            let Some(Part::Data(data)) = chunk.part else {
                return Err(reason::invalid_argument(
                    "expected archive data after the header",
                ));
            };
            written += data.len() as u64;
            if written > max {
                return Err(reason::resource_exhausted(
                    "the archive is larger than the host accepts",
                ));
            }
            let mut out = file.take().expect("the file is put back after every write");
            file = Some(
                tokio::task::spawn_blocking(move || {
                    io::Write::write_all(&mut out, &data).map(|()| out)
                })
                .await
                .map_err(|_| reason::internal("machine task failed"))?
                .map_err(status_of)?,
            );
        }
        drop(file);
        blocking(move || {
            let tag = (!tag.is_empty()).then_some(tag);
            let info = inner
                .images
                .load(&path, tag.as_deref(), inner.actor(caller))
                .map_err(status_of)?;
            Ok(inner.image_message(&info))
        })
        .await
    }

    pub(crate) async fn build_image_stream<S>(
        &self,
        caller: Caller,
        mut stream: S,
    ) -> Result<Response<wire::BuildImageResponse>, Status>
    where
        S: Stream<Item = Result<wire::BuildImageRequest, Status>> + Unpin + Send,
    {
        use wire::build_image_request::Part;
        let inner = self.inner()?;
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
            system_disks: true,
            bridge_network: !inner.bridges.is_empty(),
            bridges: inner.bridges.clone(),
            default_bridge: inner.default_bridge.clone().unwrap_or_default(),
            nat_network: inner.nat == Nat::Available,
            tcp_forward: inner.tcp_forward,
            live_disk_capture: inner.runtime.live_disk_capture(),
            memory_checkpoint: inner.checkpoints_available().is_ok(),
            volumes: true,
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
        }))
    }

    pub(crate) async fn op_save_image(
        &self,
        request: wire::SaveImageRequest,
    ) -> Result<
        Response<tokio_stream::wrappers::ReceiverStream<Result<wire::SaveImageResponse, Status>>>,
        Status,
    > {
        let inner = self.inner()?;
        let reference = inner.image_reference(Some(request.into()))?;
        // Resolve now so that an unknown image is an RPC error, not a broken stream.
        // Keep admission while the blocking lookup runs, even if its future is dropped.
        let guard = inner.enter_stream()?;
        let known = reference.clone();
        let lookup = inner.clone();
        let guard = blocking(move || {
            lookup.images.inspect(&known).map_err(status_of)?;
            Ok(guard)
        })
        .await?
        .into_inner();
        let shutdown = inner.stream_shutdown.subscribe();
        let runtime = tokio::runtime::Handle::current();
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let mut writer = ChunkWriter {
                sender: sender.clone(),
                buffer: Vec::new(),
                shutdown,
                runtime,
            };
            let result = inner
                .images
                .save(&reference, &mut writer)
                .and_then(|()| io::Write::flush(&mut writer));
            if let Err(error) = result {
                let _ = writer.runtime.block_on(send_stream(
                    &sender,
                    Err(status_of(error)),
                    &mut writer.shutdown,
                ));
            }
        });
        Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
            receiver,
        )))
    }

    pub(crate) async fn op_list_images(
        &self,
        request: wire::ListImagesRequest,
    ) -> Result<Response<wire::ListImagesResponse>, Status> {
        let inner = self.inner()?;
        blocking(move || {
            // Sorted by digest, which is unique: the cursor of the walk.
            let images = inner.images.list().map_err(status_of)?;
            let (images, next_page_token) = super::paging::page(
                "images",
                request.page_size,
                &request.page_token,
                images,
                |info| info.digest.as_str(),
            )
            .map_err(|status| *status)?;
            Ok(wire::ListImagesResponse {
                images: images
                    .iter()
                    .map(|info| inner.image_message(info))
                    .collect(),
                next_page_token,
            })
        })
        .await
    }

    pub(crate) async fn op_inspect_image(
        &self,
        request: wire::InspectImageRequest,
    ) -> Result<Response<wire::InspectImageResponse>, Status> {
        let inner = self.inner()?;
        let reference = inner.image_reference(Some(request.into()))?;
        blocking(move || {
            let detail = inner.images.inspect(&reference).map_err(status_of)?;
            Ok(wire::InspectImageResponse {
                image: Some(inner.image_message(&detail.info)),
                layers: detail
                    .layers
                    .iter()
                    .map(|layer| wire::ImageLayer {
                        digest: layer.digest.clone(),
                        size_bytes: layer.size,
                        media_type: layer.media_type.clone(),
                    })
                    .collect(),
                config_json: detail.config_json,
            })
        })
        .await
    }

    pub(crate) async fn op_pull_image(
        &self,
        request: wire::PullImageRequest,
    ) -> Result<Response<wire::Image>, Status> {
        let inner = self.inner()?;
        // Everything that can be refused is refused before any network access.
        let reference = Reference::parse(&request.reference).map_err(status_of)?;
        let platform = (!request.platform.is_empty()).then_some(request.platform.as_str());
        let info = inner.fetch(&reference, platform).await?;
        Ok(Response::new(inner.image_message(&info)))
    }

    pub(crate) async fn op_tag_image(
        &self,
        caller: Caller,
        request: wire::TagImageRequest,
    ) -> Result<Response<wire::Image>, Status> {
        let inner = self.inner()?;
        let reference = inner.image_reference(request.image)?;
        blocking(move || {
            let info = inner
                .images
                .tag(&reference, &request.tag, inner.actor(caller))
                .map_err(status_of)?;
            Ok(inner.image_message(&info))
        })
        .await
    }

    pub(crate) async fn op_remove_image(
        &self,
        caller: Caller,
        request: wire::RemoveImageRequest,
    ) -> Result<Response<wire::RemoveImageResponse>, Status> {
        let inner = self.inner()?;
        let reference = inner.image_reference(Some(request.into()))?;
        blocking(move || {
            let (info, content_deleted) = inner
                .images
                .remove(&reference, inner.actor(caller))
                .map_err(status_of)?;
            Ok(wire::RemoveImageResponse {
                image: Some(inner.image_message(&info)),
                content_deleted,
            })
        })
        .await
    }

    pub(crate) async fn op_prune_images(
        &self,
        caller: Caller,
        _: wire::PruneImagesRequest,
    ) -> Result<Response<wire::PruneImagesResponse>, Status> {
        let inner = self.inner()?;
        blocking(move || {
            let pruned = inner.images.prune(inner.actor(caller)).map_err(status_of)?;
            Ok(wire::PruneImagesResponse {
                removed_digests: pruned.removed,
                reclaimed_bytes: pruned.reclaimed_bytes + inner.prune_build_cache(),
            })
        })
        .await
    }

    pub(crate) async fn op_create_volume(
        &self,
        caller: Caller,
        request: wire::CreateVolumeRequest,
    ) -> Result<Response<wire::Volume>, Status> {
        let inner = self.inner()?;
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

    pub(crate) fn import_disk(
        &self,
        source: std::fs::File,
        id: &str,
        role: &str,
        backend: &dyn Backend,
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
        let inner = self.inner()?;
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
        let inner = self.inner()?;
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
        let inner = self.inner()?;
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
        let inner = self.inner()?;
        blocking(move || inner.snapshot(caller, request)).await
    }

    pub(crate) async fn op_get_snapshot(
        &self,
        caller: Caller,
        request: wire::GetSnapshotRequest,
    ) -> Result<Response<wire::Snapshot>, Status> {
        let inner = self.inner()?;
        let saved = inner.snapshot_ready(caller, &request.name, &request.id)?;
        Ok(Response::new(saved.wire()))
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
        let inner = self.inner()?;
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
mod build;
mod commit;
mod files;
mod metrics;
mod network;
mod plan;
mod process;
mod workload;

#[cfg(test)]
#[path = "../../tests/unit/host_grpc_machines.rs"]
mod tests;
