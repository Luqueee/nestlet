//! Unstable machine and disk interfaces for the Nestlet runtime.

use std::fmt::{self, Debug};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::time::Duration;

pub mod qemu;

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
    pub const MACOS_X86_64: Self = Self {
        os: Os::MacOs,
        arch: Arch::X86_64,
    };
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

/// How the guest starts. A backend rejects the modes it does not implement.
pub enum Boot<'a> {
    /// Kernel and initramfs handed to the hypervisor.
    Direct(DirectBoot<'a>),
    /// UEFI firmware plus a loader disk; no kernel is supplied.
    Uefi(UefiBoot<'a>),
    /// The `Uefi` machine resumed from a saved memory state instead of booting.
    Restore(RestoreBoot<'a>),
}

pub struct DirectBoot<'a> {
    pub kernel: &'a Path,
    pub initramfs: &'a Path,
    pub cmdline: &'a str,
}

pub struct UefiBoot<'a> {
    /// Machine type (for example `q35`); a saved memory state is only valid with the same one.
    pub machine: &'a str,
    /// CPU model string, likewise fixed by the saved state.
    pub cpu_model: &'a str,
    /// Value of the SMC `osk` property the guest requires; supplied by the bundle.
    pub smc_osk: &'a str,
    /// Read-only firmware code.
    pub firmware_code: &'a Path,
    /// Per-machine writable firmware variables.
    pub firmware_vars: &'a Path,
    /// Bootloader disk, attached read-only to the machine.
    pub loader_disk: &'a Path,
}

pub struct RestoreBoot<'a> {
    /// The machine definition the state was saved from.
    pub uefi: UefiBoot<'a>,
    /// Memory state file written by the hypervisor.
    pub state: &'a Path,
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

pub struct DiskAttach<'a> {
    pub path: &'a Path,
    pub role: DiskRole,
    pub format: DiskFormat,
    pub read_only: bool,
}

pub trait Backend: Debug + Send + Sync {
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities<'_>;
    fn disks(&self) -> &dyn DiskStore;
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
    /// Create a writable overlay of `overlay_format` over `base`, which is stored as `base_format`.
    fn create_overlay(
        &self,
        base: &Path,
        base_format: DiskFormat,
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
