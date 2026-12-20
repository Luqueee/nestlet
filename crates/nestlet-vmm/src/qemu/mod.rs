mod image;
mod launch;
mod passt;
mod qmp;

use std::io;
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
    /// `passt`, which serves user-mode networking; without it the backend offers none.
    passt: Option<PathBuf>,
    passt_dir: Option<PathBuf>,
}

impl QemuBackend {
    pub fn new(executable: PathBuf, image_tool: PathBuf) -> Self {
        Self {
            executable,
            image_tool,
            firmware: None,
            passt: None,
            passt_dir: None,
        }
    }

    /// Offer user-mode networking, served by the `passt` at `executable`.
    pub fn with_passt(mut self, executable: PathBuf) -> Self {
        self.passt = Some(executable);
        self
    }

    /// Keep the socket and pid file of every passt in `dir` (private to the host, and a place
    /// passt's confinement allows, such as under `/tmp`) instead of in the machine's directory.
    pub fn with_passt_dir(mut self, dir: PathBuf) -> Self {
        self.passt_dir = Some(dir);
        self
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
            user_network: self.passt.is_some().then_some(UserNetwork {
                dns: passt::RESOLVER,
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

    fn live_disk_capture(&self) -> bool {
        true
    }

    fn memory_checkpoint(&self) -> bool {
        true
    }

    fn checkpoint_compatibility(&self) -> io::Result<Vec<(String, String)>> {
        use sha2::{Digest, Sha256};
        let version = std::process::Command::new(&self.executable)
            .arg("--version")
            .output()?;
        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo")?;
        let field = |name: &str| {
            cpuinfo
                .lines()
                .find_map(|line| line.strip_prefix(name)?.split_once(':'))
                .map(|(_, value)| value.trim().to_owned())
                .unwrap_or_default()
        };
        let flags = Sha256::digest(field("flags").as_bytes());
        Ok(vec![
            ("cpu".into(), field("model name")),
            ("cpu-flags-sha256".into(), format!("{flags:x}")),
            ("machine".into(), "q35".into()),
            (
                "qemu".into(),
                String::from_utf8_lossy(&version.stdout)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            ),
        ])
    }

    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        control_socket: &Path,
    ) -> io::Result<Box<dyn Machine>> {
        let machine = launch::launch(
            &self.executable,
            self.passt.as_deref(),
            self.passt_dir.as_deref(),
            spec,
            control_socket,
        )
        .map_err(|error| {
            // A TAP the host could not attach keeps its type: callers tell it by that, not by text.
            if crate::tap::is_attach_error(&error) {
                return error;
            }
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

impl QemuMachine {
    fn monitor(&self, timeout: Duration) -> io::Result<qmp::Qmp> {
        let socket = self.qmp.as_deref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "this machine has no monitor")
        })?;
        qmp::Qmp::connect(socket, timeout)
    }
}

#[derive(Debug)]
struct QemuMachine {
    child: Child,
    /// Declared after `child`: it ends with the machine.
    passt: Option<passt::Passt>,
    stderr: Diagnostics,
    network: Option<Diagnostics>,
    qmp: Option<PathBuf>,
    captures: u32,
}

impl Machine for QemuMachine {
    fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    fn terminate(&mut self) -> io::Result<()> {
        let result = self.child.kill();
        self.passt = None;
        result
    }
    fn diagnostics(&self, exited: bool) -> String {
        self.stderr.text(exited)
    }
    fn guest_network_failed(&self) -> bool {
        self.network.as_ref().is_some_and(Diagnostics::has_output)
    }
    fn pause(&mut self, timeout: Duration) -> io::Result<()> {
        self.monitor(timeout)?
            .execute("stop", serde_json::json!({}))
            .map(drop)
    }

    fn resume(&mut self, timeout: Duration) -> io::Result<()> {
        self.monitor(timeout)?
            .execute("cont", serde_json::json!({}))
            .map(drop)
    }

    fn save_memory(&mut self, file: &Path, timeout: Duration) -> io::Result<()> {
        let mut qmp = self.monitor(timeout)?;
        qmp.execute(
            "migrate",
            serde_json::json!({ "uri": format!("file:{}", file.display()) }),
        )?;
        qmp.wait_migration(timeout)
    }

    fn load_memory(&mut self, file: &Path, timeout: Duration) -> io::Result<()> {
        let mut qmp = self.monitor(timeout)?;
        qmp.execute(
            "migrate-incoming",
            serde_json::json!({ "uri": format!("file:{}", file.display()) }),
        )?;
        qmp.wait_migration(timeout)
    }

    fn capture_disk(&mut self, new_top: &Path, timeout: Duration) -> io::Result<()> {
        let socket = self.qmp.as_deref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "this machine has no monitor")
        })?;
        let mut qmp = qmp::Qmp::connect(socket, timeout)?;
        let node = qmp
            .execute("query-block", serde_json::json!({}))?
            .as_array()
            .and_then(|devices| {
                devices
                    .iter()
                    .find(|device| device["device"] == "system")
                    .and_then(|device| device["inserted"]["node-name"].as_str())
            })
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("QMP query-block: the system disk is not attached"))?;
        self.captures += 1;
        let overlay = format!("capture{}", self.captures);
        // `new_top` already exists with the frozen view recorded as its backing file, so the
        // chain on disk is the one the caller linked, whatever name the running node used.
        qmp.execute(
            "blockdev-add",
            serde_json::json!({
                "driver": "qcow2",
                "node-name": overlay,
                "file": { "driver": "file", "filename": new_top },
                "backing": null,
            }),
        )?;
        qmp.execute(
            "blockdev-snapshot",
            serde_json::json!({ "node": node, "overlay": overlay }),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qemu_declares_only_linux_x86_64_and_user_network_only_with_passt() {
        let backend = QemuBackend::new("qemu".into(), "qemu-img".into());
        assert!(backend.capabilities().user_network.is_none());
        let backend = backend.with_passt("passt".into());
        let caps = backend.capabilities();
        assert_eq!(caps.platforms, &[Platform::LINUX_X86_64]);
        assert_eq!(caps.console, Some("ttyS0"));
        assert_eq!(caps.boots, &[BootKind::Direct]);
        let network = caps.user_network.unwrap();
        assert_eq!(network.dns, std::net::Ipv4Addr::new(10, 0, 2, 3));
        assert!(network.host_forwards);
    }
}
