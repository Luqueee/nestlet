mod confined_launch;
mod image;
mod launch;
#[cfg(target_os = "linux")]
mod passt;
mod qmp;

use crate::ManagedChild;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use crate::diagnostics::Diagnostics;
use crate::nestlet_net::{self, NestletNet};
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
    #[cfg(target_os = "linux")]
    passt: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    passt_dir: Option<PathBuf>,
    /// `nestlet-net`, used instead of `passt` when set.
    nestlet_net: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    qmp_stream: bool,
    #[cfg(target_os = "linux")]
    passt_stream: bool,
    #[cfg(target_os = "linux")]
    sealed_executable: Option<std::fs::File>,
    owner: Option<std::sync::Arc<crate::ProcessOwner>>,
}

impl QemuBackend {
    pub fn new(executable: PathBuf, image_tool: PathBuf) -> Self {
        Self {
            executable,
            image_tool,
            firmware: None,
            #[cfg(target_os = "linux")]
            passt: None,
            #[cfg(target_os = "linux")]
            passt_dir: None,
            nestlet_net: None,
            data_dir: None,
            #[cfg(target_os = "linux")]
            qmp_stream: false,
            #[cfg(target_os = "linux")]
            passt_stream: false,
            #[cfg(target_os = "linux")]
            sealed_executable: None,
            owner: None,
        }
    }

    /// Offer user-mode networking, served by the `passt` at `executable`.
    #[cfg(target_os = "linux")]
    pub fn with_passt(mut self, executable: PathBuf) -> Self {
        self.passt = Some(executable);
        self
    }

    /// Keep the socket and pid file of every passt in `dir` (private to the host, and a place
    /// passt's confinement allows, such as under `/tmp`) instead of in the machine's directory.
    #[cfg(target_os = "linux")]
    pub fn with_passt_dir(mut self, dir: PathBuf) -> Self {
        self.passt_dir = Some(dir);
        self
    }

    /// Offer user-mode networking, served by the `nestlet-net` at `executable` instead of passt.
    /// Linux machines use passt; the tests run them with the program of the other systems.
    pub fn with_nestlet_net(mut self, executable: PathBuf) -> Self {
        self.nestlet_net = Some(executable);
        self
    }

    /// Use explicit QEMU ROMs rather than discovering them relative to the executable.
    pub fn with_data_dir(mut self, dir: PathBuf) -> Self {
        self.data_dir = Some(dir);
        self
    }

    /// Use a private connected monitor instead of a named QMP socket.
    #[cfg(target_os = "linux")]
    pub fn with_qmp_stream(mut self) -> Self {
        self.qmp_stream = true;
        self
    }

    /// Connect passt over an inherited socket rather than a filesystem socket.
    #[cfg(target_os = "linux")]
    pub fn with_passt_stream(mut self) -> Self {
        self.passt_stream = true;
        self
    }

    #[doc(hidden)]
    pub fn with_process_owner(mut self, owner: std::sync::Arc<crate::ProcessOwner>) -> Self {
        self.owner = Some(owner);
        self
    }

    /// Execute QEMU from a sealed native binary through an explicit process owner.
    #[cfg(target_os = "linux")]
    pub fn with_sealed_executable(
        mut self,
        executable: std::fs::File,
        owner: std::sync::Arc<crate::ProcessOwner>,
    ) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        let required =
            libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
        let seals = unsafe { libc::fcntl(executable.as_raw_fd(), libc::F_GET_SEALS) };
        if seals < 0 || seals & required != required {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "QEMU executable is not sealed",
            ));
        }
        self.sealed_executable = Some(executable);
        self.owner = Some(owner);
        Ok(self)
    }

    /// Declare system disk boot through UEFI `firmware`.
    pub fn with_firmware(mut self, firmware: Firmware) -> Self {
        self.firmware = Some(firmware);
        self
    }
}

impl QemuBackend {
    /// The resolver of the guests with user-mode networking, if this backend offers it.
    fn resolver(&self) -> Option<std::net::Ipv4Addr> {
        if self.nestlet_net.is_some() {
            return Some(nestlet_net::GATEWAY);
        }
        #[cfg(target_os = "linux")]
        if self.passt.is_some() {
            return Some(passt::RESOLVER);
        }
        None
    }

    #[cfg(target_os = "linux")]
    fn start(
        &self,
        spec: &MachineSpec<'_>,
        socket: &Path,
        control: Option<crate::sys::LocalStream>,
        timeout: Duration,
    ) -> io::Result<QemuMachine> {
        launch::launch(
            &self.executable,
            (self.passt.as_deref(), self.nestlet_net.as_deref()),
            self.passt_dir.as_deref(),
            (
                self.data_dir.as_deref(),
                self.qmp_stream,
                self.passt_stream,
                self.sealed_executable.as_ref(),
                &self.image_tool,
                timeout,
            ),
            self.owner.as_ref(),
            spec,
            (socket, control),
        )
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
            user_network: self.resolver().map(|dns| UserNetwork {
                dns,
                host_forwards: true,
            }),
            bridge_network: cfg!(target_os = "linux"),
        }
    }

    fn process_owner(&self) -> Option<&std::sync::Arc<crate::ProcessOwner>> {
        self.owner.as_ref()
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
        image::verify_chain(&self.image_tool, disk, root, timeout, self.owner.as_ref())
    }

    fn live_disk_capture(&self) -> bool {
        true
    }

    /// WHPX does not give the state of a guest to a migration.
    fn memory_checkpoint(&self) -> bool {
        cfg!(target_os = "linux")
    }

    fn checkpoint_compatibility(&self) -> io::Result<Vec<(String, String)>> {
        use sha2::{Digest, Sha256};
        let mut command = std::process::Command::new(&self.executable);
        command.arg("--version");
        #[cfg(target_os = "linux")]
        let version = if let Some(executable) = &self.sealed_executable {
            let owner = self.owner.as_ref().expect("sealed executable has an owner");
            crate::spawner::spawn_with_executable(
                owner,
                &command,
                executable,
                (
                    crate::ProcessRedirect::Null,
                    crate::ProcessRedirect::Pipe,
                    crate::ProcessRedirect::Pipe,
                ),
                &[],
                false,
            )?
        } else {
            crate::spawner::spawn_configured(
                self.owner.as_ref(),
                command,
                crate::ProcessRedirect::Null,
                crate::ProcessRedirect::Pipe,
                crate::ProcessRedirect::Pipe,
                &[],
                false,
            )?
        };
        #[cfg(not(target_os = "linux"))]
        let version = crate::spawner::spawn_configured(
            self.owner.as_ref(),
            command,
            crate::ProcessRedirect::Null,
            crate::ProcessRedirect::Pipe,
            crate::ProcessRedirect::Pipe,
            &[],
            false,
        )?;
        let version = version.wait_with_output()?;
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
        timeout: Duration,
    ) -> io::Result<Box<dyn Machine>> {
        #[cfg(target_os = "linux")]
        let machine = self.start(spec, control_socket, None, timeout);
        #[cfg(not(target_os = "linux"))]
        let machine = {
            let _ = timeout;
            launch::launch(
                &self.executable,
                self.nestlet_net.as_deref(),
                self.data_dir.as_deref(),
                spec,
                control_socket,
            )
        };
        let machine = machine.map_err(|error| {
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

    #[cfg(target_os = "linux")]
    fn launch_connected(
        &self,
        spec: &MachineSpec<'_>,
        instance_dir: &Path,
        control: crate::sys::LocalStream,
        timeout: Duration,
    ) -> io::Result<Box<dyn Machine>> {
        let socket = instance_dir.join("control.sock");
        let machine = self.start(spec, &socket, Some(control), timeout)?;
        Ok(Box::new(machine))
    }
}

impl DiskStore for QemuBackend {
    fn process_owner(&self) -> Option<&std::sync::Arc<crate::ProcessOwner>> {
        self.owner.as_ref()
    }

    fn overlay_format(&self) -> DiskFormat {
        DiskFormat::Qcow2
    }

    fn create_overlay(
        &self,
        base: &Path,
        overlay: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        image::create_overlay(
            &self.image_tool,
            base,
            overlay,
            timeout,
            self.owner.as_ref(),
        )
    }

    fn convert_overlay(
        &self,
        overlay: &Path,
        output: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        image::convert_overlay(
            &self.image_tool,
            overlay,
            output,
            timeout,
            self.owner.as_ref(),
        )
    }
}

#[derive(Debug)]
enum Monitor {
    Path(PathBuf),
    /// Connected before the launch, which only Linux does.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Stream {
        pending: Option<crate::sys::LocalStream>,
        ready: Option<qmp::Qmp>,
    },
}

enum MonitorConnection<'a> {
    Owned(qmp::Qmp),
    Borrowed(&'a mut qmp::Qmp),
}

impl std::ops::Deref for MonitorConnection<'_> {
    type Target = qmp::Qmp;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(qmp) => qmp,
            Self::Borrowed(qmp) => qmp,
        }
    }
}

impl std::ops::DerefMut for MonitorConnection<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Owned(qmp) => qmp,
            Self::Borrowed(qmp) => qmp,
        }
    }
}

impl Monitor {
    fn connect(&mut self, timeout: Duration) -> io::Result<MonitorConnection<'_>> {
        match self {
            Self::Path(socket) => Ok(MonitorConnection::Owned(qmp::Qmp::connect(
                socket, timeout,
            )?)),
            Self::Stream { pending, ready } => {
                if ready.is_none() {
                    let stream = pending.take().ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "QMP stream initialization failed",
                        )
                    })?;
                    *ready = Some(qmp::Qmp::from_stream(stream, timeout)?);
                }
                let qmp = ready.as_mut().expect("initialized above");
                qmp.set_timeout(timeout)?;
                Ok(MonitorConnection::Borrowed(qmp))
            }
        }
    }
}

impl QemuMachine {
    fn monitor(&mut self, timeout: Duration) -> io::Result<MonitorConnection<'_>> {
        self.qmp
            .as_mut()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::Unsupported, "this machine has no monitor")
            })?
            .connect(timeout)
    }
}

#[derive(Debug)]
struct QemuMachine {
    child: ManagedChild,
    /// Declared after `child`: it ends with the machine.
    #[cfg(target_os = "linux")]
    passt: Option<passt::Passt>,
    nestlet_net: Option<NestletNet>,
    stderr: Diagnostics,
    network: Option<Diagnostics>,
    qmp: Option<Monitor>,
    #[cfg(target_os = "linux")]
    owner: Option<std::sync::Arc<crate::ProcessOwner>>,
    captures: u32,
    system_node: Option<String>,
}

impl Machine for QemuMachine {
    fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    fn terminate(&mut self) -> io::Result<()> {
        let result = self.child.kill();
        #[cfg(target_os = "linux")]
        {
            self.passt = None;
        }
        self.nestlet_net = None;
        result
    }
    fn diagnostics(&self, exited: bool) -> String {
        self.stderr.text(exited)
    }
    fn guest_network_failed(&self) -> bool {
        self.network
            .as_ref()
            .is_some_and(Diagnostics::network_failed)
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
        #[cfg(target_os = "linux")]
        let pinned = self
            .owner
            .as_ref()
            .filter(|owner| owner.mapped_descriptor().is_some())
            .map(|owner| owner.open_storage_file_mode(file, libc::O_WRONLY))
            .transpose()?;
        let mut qmp = self.monitor(timeout)?;
        #[cfg(target_os = "linux")]
        if let Some(pinned) = pinned {
            use std::os::fd::AsRawFd;
            let set = qmp.add_fd(pinned.as_raw_fd())?;
            let result = qmp
                .execute(
                    "migrate",
                    serde_json::json!({ "uri": format!("file:/dev/fdset/{set}") }),
                )
                .and_then(|_| qmp.wait_migration(timeout));
            let cleanup = qmp.execute("remove-fd", serde_json::json!({ "fdset-id": set }));
            return match (result, cleanup) {
                (Ok(()), Ok(_)) => Ok(()),
                (Err(error), Ok(_)) => Err(error),
                (Ok(()), Err(error)) => Err(error),
                (Err(error), Err(cleanup)) => Err(io::Error::other(format!(
                    "{error}; removing migration fd: {cleanup}"
                ))),
            };
        }
        qmp.execute(
            "migrate",
            serde_json::json!({ "uri": format!("file:{}", file.display()) }),
        )?;
        qmp.wait_migration(timeout)
    }

    fn load_memory(&mut self, file: &Path, timeout: Duration) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        let pinned = self
            .owner
            .as_ref()
            .filter(|owner| owner.mapped_descriptor().is_some())
            .map(|owner| owner.open_storage_file_mode(file, libc::O_RDONLY))
            .transpose()?;
        let mut qmp = self.monitor(timeout)?;
        #[cfg(target_os = "linux")]
        if let Some(pinned) = pinned {
            use std::os::fd::AsRawFd;
            let set = qmp.add_fd(pinned.as_raw_fd())?;
            let result = qmp
                .execute(
                    "migrate-incoming",
                    serde_json::json!({ "uri": format!("file:/dev/fdset/{set}") }),
                )
                .and_then(|_| qmp.wait_migration(timeout));
            let cleanup = qmp.execute("remove-fd", serde_json::json!({ "fdset-id": set }));
            return match (result, cleanup) {
                (Ok(()), Ok(_)) => Ok(()),
                (Err(error), Ok(_)) => Err(error),
                (Ok(()), Err(error)) => Err(error),
                (Err(error), Err(cleanup)) => Err(io::Error::other(format!(
                    "{error}; removing migration fd: {cleanup}"
                ))),
            };
        }
        qmp.execute(
            "migrate-incoming",
            serde_json::json!({ "uri": format!("file:{}", file.display()) }),
        )?;
        qmp.wait_migration(timeout)
    }

    fn capture_disk(&mut self, new_top: &Path, timeout: Duration) -> io::Result<()> {
        let qmp = &mut self.qmp;
        let captures = &mut self.captures;
        let system_node = &mut self.system_node;
        #[cfg(target_os = "linux")]
        let owner = &self.owner;
        let mut qmp = qmp
            .as_mut()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::Unsupported, "this machine has no monitor")
            })?
            .connect(timeout)?;
        let node = if let Some(node) = system_node.as_ref() {
            node.clone()
        } else {
            qmp.execute("query-block", serde_json::json!({}))?
                .as_array()
                .and_then(|devices| {
                    devices
                        .iter()
                        .find(|device| device["device"] == "system")
                        .and_then(|device| device["inserted"]["node-name"].as_str())
                })
                .map(str::to_owned)
                .ok_or_else(|| {
                    io::Error::other("QMP query-block: the system disk is not attached")
                })?
        };
        *captures += 1;
        let overlay = format!("capture{}", *captures);
        // `new_top` already exists with the frozen view recorded as its backing file, so the
        // chain on disk is the one the caller linked, whatever name the running node used.
        #[cfg(target_os = "linux")]
        if let Some(owner) = owner
            .as_ref()
            .filter(|owner| owner.mapped_descriptor().is_some())
        {
            use std::os::fd::AsRawFd;

            let file = owner.open_storage_file(new_top)?;
            qmp.snapshot_with_fd(&node, &overlay, file.as_raw_fd())?;
            if system_node.is_some() {
                *system_node = Some(overlay);
            }
            return Ok(());
        }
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
mod tempfile_dir {
    use std::path::{Path, PathBuf};

    pub(super) struct Dir(PathBuf);

    impl Dir {
        pub(super) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "nestlet-qmp-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub(super) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires packaged QEMU, qemu-img and KVM; set NESTLET_TEST_ENGINE_DIR"]
    fn real_qemu_uses_private_monitor_for_multiple_operations_and_cleans_up() {
        use crate::{Boot, DiskAttach, DiskRole, MachineResources, SystemDiskBoot};
        use std::{
            io::Read,
            os::{
                fd::AsRawFd,
                unix::{
                    net::{UnixListener, UnixStream},
                    process::CommandExt,
                },
            },
            process::{Command, Stdio},
            thread,
            time::Instant,
        };

        let engine = PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
        let dir = tempfile_dir::Dir::new();
        let base = dir.path().join("base.qcow2");
        let overlay = dir.path().join("overlay.qcow2");
        let vars = dir.path().join("vars.fd");
        let code = engine.join("firmware/OVMF_CODE.fd");
        std::fs::copy(engine.join("firmware/OVMF_VARS.fd"), &vars).unwrap();
        let image_tool = engine.join("bin/qemu-img");
        assert!(
            Command::new(&image_tool)
                .args(["create", "-f", "qcow2"])
                .arg(&base)
                .arg("64M")
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new(&image_tool)
                .args(["create", "-f", "qcow2", "-F", "qcow2", "-b"])
                .arg(&base)
                .arg(&overlay)
                .status()
                .unwrap()
                .success()
        );
        let socket = dir.path().join("control.sock");
        let _listener = UnixListener::bind(&socket).unwrap();
        let disks = [DiskAttach {
            path: &base,
            role: DiskRole::Root,
            format: DiskFormat::Qcow2,
            read_only: false,
        }];
        struct ShareGuard(std::process::Child);
        impl Drop for ShareGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let (qemu_share, daemon_share) = UnixStream::pair().unwrap();
        let fd = daemon_share.as_raw_fd();
        let mut command = Command::new(engine.join("bin/virtiofsd"));
        command
            .arg(format!("--connected-fd={fd}"))
            .arg(format!("--shared-dir={}", dir.path().display()))
            .args(["--sandbox=namespace", "--seccomp=none"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut share = ShareGuard(command.spawn().unwrap());
        drop(daemon_share);
        let filesystems = [crate::FilesystemAttach {
            socket: crate::FilesystemSocket::connected(qemu_share),
            tag: "test".into(),
        }];
        let network = crate::NetworkConfig::default();
        let spec = MachineSpec {
            platform: Platform::LINUX_X86_64,
            resources: MachineResources::default(),
            boot: Boot::SystemDisk(SystemDiskBoot {
                code: &code,
                vars: &vars,
            }),
            disks: &disks,
            network: Some(&network),
            filesystems: &filesystems,
            restore: false,
        };
        let backend = QemuBackend::new(engine.join("bin/qemu-system-x86_64"), image_tool)
            .with_data_dir(engine.join("share/qemu"))
            .with_passt(engine.join("bin/passt"))
            .with_passt_stream()
            .with_qmp_stream();
        struct Guard(Box<dyn Machine>);
        impl Drop for Guard {
            fn drop(&mut self) {
                if matches!(self.0.exited(), Ok(None)) {
                    let _ = self.0.terminate();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while matches!(self.0.exited(), Ok(None)) && Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        }
        let mut machine = Guard(
            backend
                .launch(&spec, &socket, Duration::from_secs(10))
                .unwrap(),
        );
        let timeout = Duration::from_secs(10);
        machine.0.pause(timeout).unwrap();
        machine.0.capture_disk(&overlay, timeout).unwrap();
        machine.0.resume(timeout).unwrap();
        assert!(!socket.with_extension("qmp").exists());
        assert!(!dir.path().join("passt.sock").exists());
        machine.0.terminate().unwrap();
        let deadline = Instant::now() + timeout;
        while machine.0.exited().unwrap().is_none() {
            assert!(Instant::now() < deadline, "QEMU did not exit");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(machine.0.pause(timeout).is_err());
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = share.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "virtiofsd did not exit after QEMU"
            );
            thread::sleep(Duration::from_millis(10));
        }

        let connected_dir = dir.path().join("connected-control");
        std::fs::create_dir(&connected_dir).unwrap();
        let (mut host_control, qemu_control) = UnixStream::pair().unwrap();
        host_control.set_read_timeout(Some(timeout)).unwrap();
        let connected_spec = MachineSpec {
            platform: Platform::LINUX_X86_64,
            resources: MachineResources::default(),
            boot: Boot::SystemDisk(SystemDiskBoot {
                code: &code,
                vars: &vars,
            }),
            disks: &disks,
            network: None,
            filesystems: &[],
            restore: false,
        };
        let mut connected = Guard(
            backend
                .launch_connected(
                    &connected_spec,
                    &connected_dir,
                    qemu_control,
                    Duration::from_secs(10),
                )
                .unwrap(),
        );
        connected.0.pause(timeout).unwrap();
        assert!(!connected_dir.join("control.sock").exists());
        connected.0.terminate().unwrap();
        let deadline = Instant::now() + timeout;
        while connected.0.exited().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "QEMU with connected control did not exit"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host_control.read(&mut [0]).unwrap(), 0);
    }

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
        let backend = backend.with_nestlet_net("nestlet-net".into());
        let network = backend.capabilities().user_network.unwrap();
        assert_eq!(network.dns, std::net::Ipv4Addr::new(10, 0, 2, 2));
    }
}
