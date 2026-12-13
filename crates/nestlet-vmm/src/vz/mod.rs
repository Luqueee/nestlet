//! Virtualization.framework backend: a Linux aarch64 guest on a macOS aarch64
//! host, run by the signed `nestlet-vz-helper` process (one per machine).
//!
//! The helper's interface is flags only (see `argv`). The machine is that child
//! process: its exit is the machine's exit and killing it stops the VM. Disks are
//! raw copy-on-write clones made with `clonefile(2)`.

mod argv;
mod disks;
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
}

impl VzBackend {
    /// `helper` is the helper executable. Disks are cloned with `clonefile(2)`, so
    /// the base and the instance directory must share an APFS volume.
    pub fn new(helper: PathBuf) -> Self {
        Self {
            helper,
            cloner: disks::clonefile,
        }
    }

    /// A backend whose clones are made by `cloner`, so disk behaviour can be tested
    /// where `clonefile(2)` does not exist.
    #[cfg(test)]
    fn with_cloner(helper: PathBuf, cloner: disks::Cloner) -> Self {
        Self { helper, cloner }
    }
}

impl Backend for VzBackend {
    fn name(&self) -> &str {
        "vz"
    }

    fn capabilities(&self) -> Capabilities<'_> {
        Capabilities {
            platforms: &[Platform::LINUX_AARCH64],
            boots: &[BootKind::Direct],
            console: Some("hvc0"),
            user_network: None,
        }
    }

    fn disks(&self) -> &dyn DiskStore {
        self
    }

    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        control_socket: &Path,
    ) -> io::Result<Box<dyn Machine>> {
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
