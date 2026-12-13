//! Unstable machine and disk interfaces for the Nestlet runtime.

use std::fmt::{self, Debug};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::time::Duration;

mod diagnostics;
pub mod macos_bundle;
pub mod qemu;
mod tool;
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
}

#[derive(Clone, Copy, Debug)]
pub struct UserNetwork {
    pub dns: Ipv4Addr,
    pub host_forwards: bool,
}

/// Opt-in user-mode networking.
#[derive(Clone, Debug, Default)]
pub struct NetworkConfig {
    /// Fixed TCP forwards owned by the instance.
    pub forwards: Vec<TcpForward>,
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
}

/// How a machine starts, one description per guest kind.
pub enum Boot<'a> {
    Direct(DirectBoot<'a>),
    MacOs(MacOsBoot<'a>),
}

impl Boot<'_> {
    pub fn kind(&self) -> BootKind {
        match self {
            Boot::Direct(_) => BootKind::Direct,
            Boot::MacOs(_) => BootKind::MacOs,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootKind {
    /// A Linux kernel and initramfs started directly with a command line.
    Direct,
    /// A macOS guest started from its installed disk and platform files.
    MacOs,
}

impl fmt::Display for BootKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BootKind::Direct => "direct Linux boot",
            BootKind::MacOs => "macOS bundle boot",
        })
    }
}

pub struct DirectBoot<'a> {
    pub kernel: &'a Path,
    pub initramfs: &'a Path,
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
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities<'_>;
    fn disks(&self) -> &dyn DiskStore;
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
    /// Launch with prevalidated options. The guest control stream connects to the supplied socket.
    fn launch(&self, spec: &MachineSpec<'_>, control_socket: &Path)
    -> io::Result<Box<dyn Machine>>;
}

pub trait Machine: Debug + Send {
    /// Return the exit status without blocking, with the VM reaped when it has exited.
    fn exited(&mut self) -> io::Result<Option<ExitStatus>>;
    /// Request termination without waiting; callers confirm it through `exited`.
    fn terminate(&mut self) -> io::Result<()>;
    fn diagnostics(&self, exited: bool) -> String;
    fn guest_network_failed(&self) -> bool;
}

pub trait DiskStore {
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
    pub child: Option<Child>,
    pub cleanup: Option<io::Error>,
}
