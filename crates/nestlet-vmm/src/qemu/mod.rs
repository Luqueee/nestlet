mod diagnostics;
mod image;
mod launch;
mod macos;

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
    macos: bool,
}

const LINUX_ONLY: &[Platform] = &[Platform::LINUX_X86_64];
const WITH_MACOS: &[Platform] = &[Platform::LINUX_X86_64, Platform::MACOS_X86_64];

impl QemuBackend {
    pub fn new(executable: PathBuf, image_tool: PathBuf) -> Self {
        Self {
            executable,
            image_tool,
            macos: false,
        }
    }

    /// Also declare and launch macOS guests. Launching still verifies the host (KVM,
    /// `kvm.ignore_msrs`) and fails with the missing condition.
    pub fn with_macos(mut self) -> Self {
        self.macos = true;
        self
    }

    /// First line of `qemu --version`, to compare with the build a memory state was saved with.
    pub fn version(&self) -> io::Result<String> {
        let output = std::process::Command::new(&self.executable)
            .arg("--version")
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "{} --version: {}",
                self.executable.display(),
                output.status
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.lines().next().unwrap_or_default().to_owned())
    }
}

impl Backend for QemuBackend {
    fn name(&self) -> &str {
        "QEMU"
    }

    fn capabilities(&self) -> Capabilities<'_> {
        Capabilities {
            platforms: if self.macos { WITH_MACOS } else { LINUX_ONLY },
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
            if !self.macos {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "this QEMU backend was not enabled for macOS guests",
                ));
            }
            let machine =
                macos::launch(&self.executable, spec, control_socket).map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("{}: {error}", self.executable.display()),
                    )
                })?;
            return Ok(Box::new(machine));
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
        let macos = backend.with_macos();
        assert_eq!(
            macos.capabilities().platforms,
            &[Platform::LINUX_X86_64, Platform::MACOS_X86_64]
        );
    }

    #[test]
    fn qemu_rejects_macos_boot_unless_enabled() {
        let backend = QemuBackend::new("qemu".into(), "qemu-img".into());
        let path = Path::new("/nonexistent");
        let spec = MachineSpec {
            platform: Platform::MACOS_X86_64,
            resources: Default::default(),
            boot: Boot::Uefi(crate::UefiBoot {
                machine: "q35",
                cpu_model: "qemu64",
                smc_osk: "osk",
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
