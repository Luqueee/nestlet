//! Virtualization.framework backend: a Linux aarch64 or macOS aarch64 guest on a
//! macOS aarch64 host, run by the signed `nestlet-vz-helper` process (one per machine).
//!
//! The helper's interface is flags only (see `argv`). The machine is that child
//! process: its exit is the machine's exit and killing it stops the VM. Disks are
//! raw copy-on-write clones made with `clonefile(2)`.

mod argv;
mod disks;
mod macos;
#[cfg(test)]
mod tests;

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

use crate::diagnostics::Diagnostics;
use crate::{
    Backend, BootKind, Capabilities, DiskFormat, DiskStore, ImageError, Machine, MachineSpec,
    Platform,
};

/// Backend that starts one `nestlet-vz-helper` process per machine.
///
/// It declares no user network and no host forwards: the helper attaches no
/// network device.
#[derive(Debug)]
pub struct VzBackend {
    helper: PathBuf,
    cloner: disks::Cloner,
    guest: Guest,
}

#[derive(Debug)]
enum Guest {
    Linux,
    MacOs { bundle: PathBuf },
}

/// Virtio socket port the macOS guest agent connects to on the host.
pub const CONTROL_VSOCK_PORT: u32 = 1024;

impl VzBackend {
    /// `helper` is the helper executable. Disks are cloned with `clonefile(2)`, so
    /// the base and the instance directory must share an APFS volume.
    pub fn new(helper: PathBuf) -> Self {
        Self {
            helper,
            cloner: disks::clonefile,
            guest: Guest::Linux,
        }
    }

    /// A backend for macOS guests booted from the bundle in `bundle`, which
    /// [`crate::macos_bundle::verify`] checks before each start.
    pub fn macos(helper: PathBuf, bundle: PathBuf) -> Self {
        Self {
            guest: Guest::MacOs { bundle },
            ..Self::new(helper)
        }
    }

    /// A backend whose clones are made by `cloner`, so disk behaviour can be tested
    /// where `clonefile(2)` does not exist.
    #[cfg(test)]
    fn with_cloner(helper: PathBuf, cloner: disks::Cloner) -> Self {
        Self {
            cloner,
            ..Self::new(helper)
        }
    }
}

impl Backend for VzBackend {
    fn name(&self) -> &str {
        "vz"
    }

    fn capabilities(&self) -> Capabilities<'_> {
        match self.guest {
            Guest::Linux => Capabilities {
                bridge_network: false,
                platforms: &[Platform::LINUX_AARCH64],
                boots: &[BootKind::Direct],
                console: Some("hvc0"),
                user_network: None,
            },
            Guest::MacOs { .. } => Capabilities {
                bridge_network: false,
                platforms: &[Platform::MACOS_AARCH64],
                boots: &[BootKind::MacOs],
                console: None,
                user_network: None,
            },
        }
    }

    fn disks(&self) -> &dyn DiskStore {
        self
    }

    fn macos_bundle(&self) -> Option<&Path> {
        match &self.guest {
            Guest::Linux => None,
            Guest::MacOs { bundle } => Some(bundle),
        }
    }

    /// Clone the bundle's disk and auxiliary storage into `directory`. Cloning that is not
    /// possible fails with the clone call's error, never falls back to a copy, never
    /// replaces an existing file, and leaves no partial file behind.
    fn prepare_macos_instance(
        &self,
        bundle: &crate::macos_bundle::Bundle,
        directory: &Path,
    ) -> Result<crate::MacOsInstance, ImageError> {
        self.prepare_macos(bundle, directory)
    }

    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        control_socket: &Path,
        _timeout: std::time::Duration,
    ) -> io::Result<Box<dyn Machine>> {
        if !spec.filesystems.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backend vz does not support directory mounts (virtio-fs)",
            ));
        }
        let kind = spec.boot.kind();
        if !self.capabilities().boots.contains(&kind) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("backend vz does not support {kind} for this guest"),
            ));
        }
        let machine = launch(&self.helper, spec, control_socket).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", self.helper.display()))
        })?;
        Ok(Box::new(machine))
    }
}

impl DiskStore for VzBackend {
    fn overlay_format(&self) -> DiskFormat {
        DiskFormat::Raw
    }

    fn create_overlay(
        &self,
        base: &Path,
        overlay: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        disks::create_overlay(self.cloner, base, overlay, timeout)
    }

    fn convert_overlay(
        &self,
        overlay: &Path,
        output: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        disks::convert_overlay(self.cloner, overlay, output, timeout)
    }
}

fn launch(helper: &Path, spec: &MachineSpec<'_>, control_socket: &Path) -> io::Result<VzMachine> {
    let args = argv::helper_args(spec, control_socket)?;
    let (reader, writer) = UnixStream::pair()?;
    let stderr = Diagnostics::start(reader)?;
    let child = Command::new(helper)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()?;
    Ok(VzMachine { child, stderr })
}

#[derive(Debug)]
struct VzMachine {
    child: Child,
    stderr: Diagnostics,
}

impl Machine for VzMachine {
    fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    fn terminate(&mut self) -> io::Result<()> {
        self.child.kill()
    }
    fn diagnostics(&self, exited: bool) -> String {
        self.stderr.text(exited)
    }
    fn guest_network_failed(&self) -> bool {
        false
    }
}
