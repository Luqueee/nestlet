//! Unstable machine and disk interfaces for the Nestlet runtime.

// A child holds more handles on Windows, which takes `ImageError` over the limit of the lint.
#![cfg_attr(windows, allow(clippy::result_large_err))]

use std::fmt::{self, Debug};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

mod diagnostics;
pub mod macos_bundle;
mod nestlet_net;
pub mod orphans;
pub mod qemu;
mod spawner;
#[doc(hidden)]
pub use spawner::{
    ManagedChild, ProcessOwner, ProcessRedirect, check_spawner, spawn as spawn_owned,
    spawn_configured,
};
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use spawner::{ProcessCommand, spawn_embedded};
#[doc(hidden)]
pub mod sys;
pub mod tap;
mod tool;
#[cfg(unix)]
pub mod vz;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Os {
    Linux,
    MacOs,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Arch {
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

impl Platform {
    pub const LINUX_X86_64: Self = Self {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    pub const LINUX_AARCH64: Self = Self {
        os: Os::Linux,
        arch: Arch::Aarch64,
    };
    pub const MACOS_AARCH64: Self = Self {
        os: Os::MacOs,
        arch: Arch::Aarch64,
    };

    /// The way a machine of this platform is booted.
    pub fn boot_kind(self) -> BootKind {
        match self.os {
            Os::Linux => BootKind::Direct,
            Os::MacOs => BootKind::MacOs,
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let os = match self.os {
            Os::Linux => "linux",
            Os::MacOs => "macos",
        };
        let arch = match self.arch {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        };
        write!(f, "{os}/{arch}")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MachineResources {
    pub cpus: u32,
    pub memory_mib: u32,
}

impl Default for MachineResources {
    fn default() -> Self {
        Self {
            cpus: 1,
            memory_mib: 256,
        }
    }
}

impl MachineResources {
    pub fn validate(self) -> io::Result<()> {
        if self.cpus == 0 || self.memory_mib == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "vCPU count and memory must be nonzero",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Capabilities<'a> {
    pub platforms: &'a [Platform],
    /// Boot descriptions the backend can launch.
    pub boots: &'a [BootKind],
    /// Linux console device the guest kernel is told to use (`console=<name>`);
    /// `None` for a backend whose guests have no kernel command line.
    pub console: Option<&'static str>,
    pub user_network: Option<UserNetwork>,
    /// Whether the backend can attach a guest NIC to an existing host bridge.
    pub bridge_network: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct UserNetwork {
    pub dns: Ipv4Addr,
    pub host_forwards: bool,
}

/// Whether `path` fits `sockaddr_un`, NUL included. The files of a machine that outlives its host
/// lie deep in the store, so a store in a home directory already goes past it.
pub fn fits_socket_address(path: &std::path::Path) -> bool {
    path.as_os_str().len() < sys::SOCKET_PATH_BYTES
}

/// The NIC MAC used by an isolated user-mode network.
pub const USER_NETWORK_MAC: &str = "52:54:00:12:34:56";

/// Opt-in user-mode networking.
#[derive(Clone, Debug, Default)]
pub struct NetworkConfig {
    /// Fixed TCP forwards owned by the instance.
    pub forwards: Vec<TcpForward>,
    /// Let the guest reach the host's loopback services through the gateway address. Off unless
    /// a caller of this crate asks; the host's machines never do (only lab tests that serve DNS,
    /// HTTP or a proxy on the host's 127.0.0.1).
    pub host_loopback: bool,
    /// Attach to an existing host bridge instead of user-mode networking.
    /// Mutually exclusive with `forwards`; the guest owns its address.
    pub bridge: Option<BridgeAttachment>,
}

/// A NIC on an existing host bridge with its own MAC address. Each launch creates a TAP of
/// its own on the bridge with `tap_source` and keeps it only as long as that VM lives.
#[derive(Clone, Debug)]
pub struct BridgeAttachment {
    /// Existing Linux bridge interface name.
    pub bridge: String,
    /// Guest MAC address; every launch of the machine reuses it.
    pub mac: [u8; 6],
    #[cfg(target_os = "linux")]
    pub tap_source: tap::TapSource,
}

impl BridgeAttachment {
    /// A fresh locally administered unicast MAC for `bridge`.
    pub fn new(bridge: impl Into<String>) -> io::Result<Self> {
        let mut mac = [0u8; 6];
        sys::random(&mut mac)?;
        mac[0] = (mac[0] & 0xfc) | 0x02;
        Ok(Self {
            bridge: bridge.into(),
            mac,
            #[cfg(target_os = "linux")]
            tap_source: tap::create,
        })
    }

    /// Linux interface names are 1-15 bytes of non-space, non-slash, non-comma text.
    pub fn is_valid_bridge_name(name: &str) -> bool {
        (1..=15).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    }

    pub fn mac_string(&self) -> String {
        let m = self.mac;
        format!(
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            m[0], m[1], m[2], m[3], m[4], m[5]
        )
    }
}

/// A host-loopback TCP listener and its guest destination.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TcpForward {
    /// IPv4 loopback address and nonzero TCP port.
    pub host: SocketAddrV4,
    /// Guest IPv4 address and nonzero TCP port.
    pub guest: SocketAddrV4,
}

pub struct MachineSpec<'a> {
    pub platform: Platform,
    pub resources: MachineResources,
    pub boot: Boot<'a>,
    /// Disks in guest attachment order.
    pub disks: &'a [DiskAttach<'a>],
    pub network: Option<&'a NetworkConfig>,
    /// Host directories served to the guest over virtio-fs, in device order. Each socket is
    /// the vhost-user socket of a filesystem daemon that outlives the launch; the backend only
    /// connects to it. A restored machine needs the same list, in the same order, as the one
    /// that was saved. Empty is a machine without directory mounts.
    pub filesystems: &'a [FilesystemAttach],
    /// Start paused, waiting for [`Machine::load_memory`], instead of booting the guest.
    pub restore: bool,
}

/// A virtio-fs daemon endpoint.
#[derive(Clone, Debug)]
pub enum FilesystemSocket {
    /// Existing daemon listening on a filesystem socket.
    Path(PathBuf),
    /// A connected endpoint consumed by the first QEMU launch.
    Connected(std::sync::Arc<std::sync::Mutex<Option<sys::LocalStream>>>),
}

impl FilesystemSocket {
    pub fn connected(stream: sys::LocalStream) -> Self {
        Self::Connected(std::sync::Arc::new(std::sync::Mutex::new(Some(stream))))
    }
}

impl PartialEq for FilesystemSocket {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Path(left), Self::Path(right)) => left == right,
            (Self::Connected(left), Self::Connected(right)) => std::sync::Arc::ptr_eq(left, right),
            _ => false,
        }
    }
}

impl Eq for FilesystemSocket {}

impl From<PathBuf> for FilesystemSocket {
    fn from(path: PathBuf) -> Self {
        Self::Path(path)
    }
}

impl From<&str> for FilesystemSocket {
    fn from(path: &str) -> Self {
        Self::Path(path.into())
    }
}

/// A virtio-fs device: the guest mounts `tag` from the filesystem daemon.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FilesystemAttach {
    /// Endpoint of the vhost-user filesystem daemon.
    pub socket: FilesystemSocket,
    /// Mount tag the guest sees: 1 to 36 bytes, none of them a comma.
    pub tag: String,
}

impl FilesystemAttach {
    /// virtio-fs tags are at most 36 bytes; a comma would add options to the device.
    pub fn validate(&self) -> io::Result<()> {
        let ok = (1..=36).contains(&self.tag.len())
            && self.tag.bytes().all(|b| b.is_ascii_graphic() && b != b',');
        if ok {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid filesystem tag {:?}", self.tag),
            ))
        }
    }
}

/// How a machine starts, one description per guest kind.
pub enum Boot<'a> {
    Direct(DirectBoot<'a>),
    MacOs(MacOsBoot<'a>),
    SystemDisk(SystemDiskBoot<'a>),
}

impl Boot<'_> {
    pub fn kind(&self) -> BootKind {
        match self {
            Boot::Direct(_) => BootKind::Direct,
            Boot::MacOs(_) => BootKind::MacOs,
            Boot::SystemDisk(_) => BootKind::SystemDisk,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootKind {
    /// A Linux kernel and initramfs started directly with a command line.
    Direct,
    /// A macOS guest started from its installed disk and platform files.
    MacOs,
    /// A bootable Linux system disk started by firmware; the guest runs its own kernel.
    SystemDisk,
}

impl fmt::Display for BootKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BootKind::Direct => "direct Linux boot",
            BootKind::MacOs => "macOS bundle boot",
            BootKind::SystemDisk => "system disk boot",
        })
    }
}

/// UEFI firmware files of one system disk instance. The root entry of
/// [`MachineSpec::disks`] is the bootable disk.
pub struct SystemDiskBoot<'a> {
    /// Read-only firmware code.
    pub code: &'a Path,
    /// Private writable copy of the firmware variable store.
    pub vars: &'a Path,
}
/// Host UEFI firmware for system disk guests.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Firmware {
    pub code: PathBuf,
    /// Pristine variable store; each instance boots from its own copy.
    pub vars_template: PathBuf,
}
pub struct DirectBoot<'a> {
    pub kernel: &'a Path,
    pub initramfs: &'a Path,
    /// Firmware that starts the kernel; the backend's default when `None`. Only QEMU reads it.
    pub firmware: Option<&'a Path>,
    pub cmdline: &'a str,
}

/// Per-instance files of a macOS guest; its disk is the root entry of
/// [`MachineSpec::disks`].
pub struct MacOsBoot<'a> {
    pub hardware_model: &'a Path,
    pub auxiliary_storage: &'a Path,
    pub machine_identifier: &'a Path,
}

impl<'a> Boot<'a> {
    /// The direct boot description, or the error every backend that cannot launch
    /// another kind reports.
    pub fn direct(&self, backend: &str) -> io::Result<&DirectBoot<'a>> {
        match self {
            Boot::Direct(direct) => Ok(direct),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("backend {backend} does not support {}", other.kind()),
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskRole {
    Root,
    Workspace,
    Input,
    /// A durable data volume. The guest finds it at `/dev/disk/by-id/virtio-nstvol<N>`, where
    /// N counts the volumes in attachment order from zero.
    Volume,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskFormat {
    Qcow2,
    Raw,
}

impl DiskFormat {
    /// File name extension for disks of this format.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Qcow2 => "qcow2",
            Self::Raw => "raw",
        }
    }
}

pub struct DiskAttach<'a> {
    pub path: &'a Path,
    pub role: DiskRole,
    pub format: DiskFormat,
    pub read_only: bool,
}

/// Files of one macOS instance inside its directory. Its system disk is the root entry of
/// [`MachineSpec::disks`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MacOsInstance {
    pub disk: PathBuf,
    pub auxiliary_storage: PathBuf,
    /// Not created by the backend's preparation: the helper generates and writes it.
    pub machine_identifier: PathBuf,
}

pub trait Backend: Debug + Send + Sync {
    #[doc(hidden)]
    fn process_owner(&self) -> Option<&std::sync::Arc<ProcessOwner>> {
        None
    }
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities<'_>;
    fn disks(&self) -> &dyn DiskStore;
    /// Firmware of a backend that boots system disks.
    fn firmware(&self) -> Option<&Firmware> {
        None
    }
    /// Check that `disk` and its whole backing chain are local qcow2 files inside the
    /// authorized `root`, bounded in depth and free of external data files, then return
    /// its canonical path. Nothing is created or modified.
    fn verify_system_disk(
        &self,
        disk: &Path,
        _root: &Path,
        _timeout: Duration,
    ) -> Result<PathBuf, ImageError> {
        Err(ImageError {
            stage: "verify system disk",
            path: disk.to_owned(),
            source: io::Error::new(
                io::ErrorKind::Unsupported,
                "this backend does not boot system disks",
            ),
            child: None,
            cleanup: None,
        })
    }
    /// The bundle directory of a backend that runs macOS guests.
    fn macos_bundle(&self) -> Option<&Path> {
        None
    }
    /// Make the per-instance files of a macOS guest in `directory` from a verified bundle.
    /// The bundle is only read; a failure leaves no file behind.
    fn prepare_macos_instance(
        &self,
        _bundle: &macos_bundle::Bundle,
        directory: &Path,
    ) -> Result<MacOsInstance, ImageError> {
        Err(ImageError {
            stage: "prepare macOS instance",
            path: directory.to_owned(),
            source: io::Error::new(
                io::ErrorKind::Unsupported,
                "this backend does not run macOS guests",
            ),
            child: None,
            cleanup: None,
        })
    }
    /// Whether a running system machine can freeze its disk view and keep running on a new
    /// overlay (see [`Machine::capture_disk`]). Independent of memory checkpoints.
    fn live_disk_capture(&self) -> bool {
        false
    }
    /// Whether a running system machine can save its memory and be restored from it. Needs
    /// [`Self::live_disk_capture`] for the disk half of a checkpoint.
    fn memory_checkpoint(&self) -> bool {
        false
    }
    /// Facts a saved memory image depends on, as sorted `(property, value)` pairs. A restore
    /// is only attempted when every pair equals the one recorded at capture.
    fn checkpoint_compatibility(&self) -> io::Result<Vec<(String, String)>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this backend has no memory checkpoints",
        ))
    }
    /// Launch with prevalidated options. The guest control stream connects to the supplied socket.
    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        control_socket: &Path,
        timeout: Duration,
    ) -> io::Result<Box<dyn Machine>>;

    /// Launch with an already connected guest-control stream.
    fn launch_connected(
        &self,
        _spec: &MachineSpec<'_>,
        _instance_dir: &Path,
        _control: sys::LocalStream,
        _timeout: Duration,
    ) -> io::Result<Box<dyn Machine>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this backend does not support a connected guest-control stream",
        ))
    }
}

pub trait Machine: Debug + Send {
    /// Return the exit status without blocking, with the VM reaped when it has exited.
    fn exited(&mut self) -> io::Result<Option<ExitStatus>>;
    /// Request termination without waiting; callers confirm it through `exited`.
    fn terminate(&mut self) -> io::Result<()>;
    fn diagnostics(&self, exited: bool) -> String;
    fn guest_network_failed(&self) -> bool;
    /// Make the running machine continue on `new_top`, an existing qcow2 overlay whose
    /// backing file is the frozen view of the current top of the root disk, and freeze that
    /// current top. Atomic for the guest. Only for backends reporting `live_disk_capture`.
    fn capture_disk(&mut self, _new_top: &Path, _timeout: Duration) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this machine cannot capture its disk while running",
        ))
    }
    /// Stop the guest's CPUs without ending the machine.
    fn pause(&mut self, _timeout: Duration) -> io::Result<()> {
        Err(unsupported_checkpoint())
    }
    /// Let a paused machine run again, including after [`Self::save_memory`].
    fn resume(&mut self, _timeout: Duration) -> io::Result<()> {
        Err(unsupported_checkpoint())
    }
    /// Write the machine's memory and device state to `file` and wait until it is complete.
    /// The machine is left paused; call [`Self::resume`] to continue it.
    fn save_memory(&mut self, _file: &Path, _timeout: Duration) -> io::Result<()> {
        Err(unsupported_checkpoint())
    }
    /// For a machine launched with `restore`: load `file` and wait until the state is in
    /// place. The machine is left paused; call [`Self::resume`] to run it.
    fn load_memory(&mut self, _file: &Path, _timeout: Duration) -> io::Result<()> {
        Err(unsupported_checkpoint())
    }
}

fn unsupported_checkpoint() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "this machine has no memory checkpoints",
    )
}

pub trait DiskStore {
    /// Per-instance owner for storage-backed disk operations, when configured.
    fn process_owner(&self) -> Option<&std::sync::Arc<ProcessOwner>> {
        None
    }

    /// Format of writable instance overlays produced by this store.
    fn overlay_format(&self) -> DiskFormat;
    fn create_overlay(
        &self,
        base: &Path,
        overlay: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError>;
    fn convert_overlay(
        &self,
        overlay: &Path,
        output: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError>;
}

#[derive(Debug)]
pub struct ImageError {
    pub stage: &'static str,
    pub path: PathBuf,
    pub source: io::Error,
    /// If present, the caller must retain resources until the helper exits.
    pub child: Option<ManagedChild>,
    pub cleanup: Option<io::Error>,
}
