mod image;
mod launch;

use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::time::Duration;

use crate::diagnostics::Diagnostics;
use crate::{
    Backend, BootKind, Capabilities, DiskFormat, DiskStore, Firmware, ImageError, Machine,
    MachineSpec, Platform, UserNetwork,
};

#[derive(Debug)]
pub struct QemuBackend {
    executable: PathBuf,
    image_tool: PathBuf,
    firmware: Option<Firmware>,
}

impl QemuBackend {
    pub fn new(executable: PathBuf, image_tool: PathBuf) -> Self {
        Self {
            executable,
            image_tool,
            firmware: None,
        }
    }

    /// Declare system disk boot through UEFI `firmware`.
    pub fn with_firmware(mut self, firmware: Firmware) -> Self {
        self.firmware = Some(firmware);
        self
    }
}

impl Backend for QemuBackend {
    fn name(&self) -> &str {
        "QEMU"
    }

    fn capabilities(&self) -> Capabilities<'_> {
        Capabilities {
            platforms: &[Platform::LINUX_X86_64],
            boots: if self.firmware.is_some() {
                &[BootKind::Direct, BootKind::SystemDisk]
            } else {
                &[BootKind::Direct]
            },
            console: Some("ttyS0"),
            user_network: Some(UserNetwork {
                dns: Ipv4Addr::new(10, 0, 2, 3),
                host_forwards: true,
            }),
            bridge_network: true,
        }
    }

    fn disks(&self) -> &dyn DiskStore {
        self
    }

    fn firmware(&self) -> Option<&Firmware> {
        self.firmware.as_ref()
    }

    fn verify_system_disk(
        &self,
        disk: &Path,
        root: &Path,
        timeout: Duration,
    ) -> Result<PathBuf, ImageError> {
        image::verify_chain(&self.image_tool, disk, root, timeout)
    }

    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        control_socket: &Path,
    ) -> io::Result<Box<dyn Machine>> {
        let machine = launch::launch(&self.executable, spec, control_socket).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("{}: {error}", self.executable.display()),
            )
        })?;
        Ok(Box::new(machine))
    }
}

impl DiskStore for QemuBackend {
    fn overlay_format(&self) -> DiskFormat {
        DiskFormat::Qcow2
    }

    fn create_overlay(
        &self,
        base: &Path,
        overlay: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        image::create_overlay(&self.image_tool, base, overlay, timeout)
    }

    fn convert_overlay(
        &self,
        overlay: &Path,
        output: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        image::convert_overlay(&self.image_tool, overlay, output, timeout)
    }
}

#[derive(Debug)]
struct QemuMachine {
    child: Child,
    stderr: Diagnostics,
    network: Option<Diagnostics>,
}

impl Machine for QemuMachine {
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
        self.network.as_ref().is_some_and(Diagnostics::has_output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qemu_declares_only_linux_x86_64_and_its_user_network() {
        let backend = QemuBackend::new("qemu".into(), "qemu-img".into());
        let caps = backend.capabilities();
        assert_eq!(caps.platforms, &[Platform::LINUX_X86_64]);
        assert_eq!(caps.console, Some("ttyS0"));
        assert_eq!(caps.boots, &[BootKind::Direct]);
        let network = caps.user_network.unwrap();
        assert_eq!(network.dns, Ipv4Addr::new(10, 0, 2, 3));
        assert!(network.host_forwards);
    }
}
