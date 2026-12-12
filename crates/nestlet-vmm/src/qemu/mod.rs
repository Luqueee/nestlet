mod diagnostics;
mod image;
mod launch;

use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::time::Duration;

use crate::{
    Backend, Boot, Capabilities, DiskFormat, DiskStore, ImageError, Machine, MachineSpec, Platform,
    UserNetwork,
};
use diagnostics::Diagnostics;

#[derive(Debug)]
pub struct QemuBackend {
    executable: PathBuf,
    image_tool: PathBuf,
}

impl QemuBackend {
    pub fn new(executable: PathBuf, image_tool: PathBuf) -> Self {
        Self {
            executable,
            image_tool,
        }
    }
}

impl Backend for QemuBackend {
    fn name(&self) -> &str {
        "QEMU"
    }

    fn capabilities(&self) -> Capabilities<'_> {
        Capabilities {
            platforms: &[Platform::LINUX_X86_64],
            user_network: Some(UserNetwork {
                dns: Ipv4Addr::new(10, 0, 2, 3),
                host_forwards: true,
            }),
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
        let Boot::Direct(boot) = &spec.boot else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the QEMU backend supports direct boot only",
            ));
        };
        let machine =
            launch::launch(&self.executable, spec, boot, control_socket).map_err(|error| {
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
        base_format: DiskFormat,
        overlay: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        image::create_overlay(&self.image_tool, base, base_format, overlay, timeout)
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
        let network = caps.user_network.unwrap();
        assert_eq!(network.dns, Ipv4Addr::new(10, 0, 2, 3));
        assert!(network.host_forwards);
    }

    #[test]
    fn qemu_rejects_boot_modes_it_does_not_implement() {
        let backend = QemuBackend::new("qemu".into(), "qemu-img".into());
        let path = Path::new("/nonexistent");
        let spec = MachineSpec {
            platform: Platform::MACOS_X86_64,
            resources: Default::default(),
            boot: Boot::Uefi(crate::UefiBoot {
                firmware_code: path,
                firmware_vars: path,
                loader_disk: path,
            }),
            disks: &[],
            network: None,
        };
        let error = backend.launch(&spec, path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(Platform::MACOS_X86_64.to_string(), "macos/x86_64");
    }
}
