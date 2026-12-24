//! The QEMU side of a machine: how [`QemuRuntime`] boots, resumes and adopts one, and the
//! booted guest behind [`Instance`].

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use super::mounts::DirectoryMount;
use super::shutdown::kill_processes;
use super::{
    BootFailure, DEFAULT_EXEC, DEFAULT_OUTPUT, Execution, GUEST_PATH, ImageSource, Instance, NEVER,
    ProcessHost, Runtime, VolumeMount, files, guest_succeeds, network, process,
};
use crate::disk_snapshots::{BASE, DISK, link};
use crate::host_grpc::faults;
#[cfg(target_os = "linux")]
use crate::shared_volume::{Share, copy_as_owner};
use crate::{
    Backend, Checkpoint, DiskManifest, ExitStatus, FrozenDisk, Host, LogMode, MachineResources,
    MemoryImage, NetworkConfig, OutputCallback, ProcessOutcome, ProcessRequest, SystemDiskStore,
    SystemWorkspaceConfig, Workspace, WorkspaceProcessRequest,
};

/// The disk of the snapshot a machine was started from, while a new snapshot of it is prepared.
const LOWER: &str = "lower.qcow2";
/// The links that a kept machine has to the root disk and to the disk of its image.
const KEPT_ROOT: &str = "base-root";
const KEPT_IMAGE: &str = "base-image";
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a running command looks at whether its caller is still there.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// The tag the guest mounts the `index`th directory by.
fn tag(index: usize) -> String {
    format!("nstdir{index}")
}

/// The commands, run one by one as guest root, that mount each directory by its tag. A restored
/// guest still holds the mounts of the machine that was saved, whose daemon is gone, so those
/// are detached first.
fn directory_commands(directories: &[DirectoryMount], remount: bool) -> Vec<Vec<String>> {
    let argv = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let mut commands = Vec::new();
    for (index, directory) in directories.iter().enumerate() {
        let path = directory.guest_path.as_str();
        if remount {
            commands.push(argv(&["umount", "-l", path]));
        }
        commands.push(argv(&["mkdir", "-p", path]));
        let mut mount = argv(&["mount", "-t", "virtiofs"]);
        if directory.read_only {
            mount.extend(argv(&["-o", "ro"]));
        }
        mount.extend([tag(index), path.to_owned()]);
        commands.push(mount);
    }
    commands
}

/// What a machine mounts besides its disk.
#[derive(Clone, Copy, Default)]
struct Mounts<'a> {
    volumes: &'a [VolumeMount],
    directories: &'a [DirectoryMount],
}

/// Wait for each volume's device (udev names it after the disk serial) and mount it.
/// Paths were validated to the characters `[A-Za-z0-9_./-]`, so single quotes are safe.
fn mount_script(volumes: &[VolumeMount]) -> String {
    let mut script = String::from("set -e\n");
    for (index, volume) in volumes.iter().enumerate() {
        let device = format!("/dev/disk/by-id/virtio-nstvol{index}");
        script += &format!(
            "for i in $(seq 100); do [ -b {device} ] && break; sleep 0.1; done\n\
             mkdir -p '{path}'\nmount -o noatime {device} '{path}'\n",
            path = volume.guest_path
        );
    }
    script
}

/// Bytes of one output stream up to a cap; the rest is dropped and flagged.
pub(in crate::host_grpc) struct Capture {
    pub(super) bytes: Vec<u8>,
    pub(super) truncated: bool,
    cap: usize,
}

impl Capture {
    pub(super) fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::new(),
            truncated: false,
            cap,
        }
    }

    pub(super) fn push(&mut self, chunk: &[u8]) {
        let take = chunk.len().min(self.cap - self.bytes.len());
        self.bytes.extend_from_slice(&chunk[..take]);
        self.truncated |= take < chunk.len();
    }
}

pub(in crate::host_grpc) struct QemuRuntime {
    backend: Arc<dyn Backend>,
    disk_root: PathBuf,
    /// Where run files and captured views live: the host's scratch directory (`disk_root`
    /// until `use_scratch`). A capture hard-links a run file, so they share a file system.
    session: PathBuf,
    /// Prepares images and boots them with the controlled kernel.
    host: Arc<Host>,
    /// Only a QEMU host has it.
    qemu_img: Option<PathBuf>,
}

impl QemuRuntime {
    pub(in crate::host_grpc) fn new(
        backend: Arc<dyn Backend>,
        disk_root: PathBuf,
        host: Arc<Host>,
        qemu_img: Option<PathBuf>,
    ) -> Self {
        Self {
            backend,
            session: disk_root.clone(),
            disk_root,
            host,
            qemu_img,
        }
    }

    /// `path` as a child process of this host opens it.
    fn child_path(&self, path: &Path) -> io::Result<PathBuf> {
        #[cfg(target_os = "linux")]
        if let Some(storage) = self
            .backend
            .process_owner()
            .and_then(|process| process.root::<crate::RuntimeStorage>())
        {
            return Ok(Path::new("/proc/self/fd")
                .join(crate::RuntimeStorage::CHILD_ROOT_FD.to_string())
                .join(storage.relative_path(path)?));
        }
        Ok(path.to_owned())
    }

    fn qemu_img(&self, args: &[&str], paths: &[&Path], timeout: Duration) -> io::Result<()> {
        let program = self.qemu_img.as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "this host has no qemu-img")
        })?;
        let mut command = std::process::Command::new(program);
        command.args(args);
        for path in paths {
            command.arg(self.child_path(path)?);
        }
        let mut child = nestlet_vmm::spawn_configured(
            self.backend.process_owner(),
            command,
            nestlet_vmm::ProcessRedirect::Null,
            nestlet_vmm::ProcessRedirect::Pipe,
            nestlet_vmm::ProcessRedirect::Pipe,
            &[],
            false,
        )?;
        let started = Instant::now();
        while child.try_wait()?.is_none() {
            if started.elapsed() >= timeout {
                child.kill()?;
                child.wait()?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("qemu-img {} timed out", args[0]),
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let output = child.wait_with_output()?;
        if output.status.success() {
            return Ok(());
        }
        Err(tool_failure(format!(
            "qemu-img {}: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// A failure that a disk tool reported in words only.
fn tool_failure(message: String) -> io::Error {
    let kind = if message.contains("No space left on device") {
        io::ErrorKind::StorageFull
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(kind, message)
}

/// What a launch continues from, besides the disk.
#[derive(Default)]
struct Origin {
    /// The captured view the disk is, kept alive by the machine.
    pin: Option<Arc<FrozenDisk>>,
    /// The memory to resume instead of booting.
    restore: Option<MemoryImage>,
}

/// Start one daemon per directory, and describe the devices that connect a VM to them.
#[cfg(target_os = "linux")]
fn serve(
    directories: &[DirectoryMount],
    backend: &dyn Backend,
    qemu_img: Option<&Path>,
    timeout: Duration,
) -> Result<(Vec<Share>, Vec<nestlet_vmm::FilesystemAttach>), BootFailure> {
    let refused = |error: io::Error| BootFailure {
        message: format!("serve directories: {error}"),
        retained: None,
        network_unavailable: false,
    };
    if directories.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let owned = backend.process_owner();
    let virtiofsd = if owned.is_some() {
        qemu_img
            .and_then(Path::parent)
            .ok_or_else(|| refused(io::Error::other("qemu-img has no engine directory")))?
            .join("virtiofsd")
    } else {
        crate::host::tool("virtiofsd", None).map_err(refused)?
    };
    let system = owned.is_none() && crate::install::is_system();
    let mut shares = Vec::with_capacity(directories.len());
    let mut attach = Vec::with_capacity(directories.len());
    for (index, directory) in directories.iter().enumerate() {
        let mut share = if let Some(owner) = owned {
            Share::start_owned(
                owner,
                crate::shared_volume::OwnedShareSpec {
                    owner: directory.owner,
                    source: &directory.source,
                    read_only: directory.read_only,
                    guest_uid: directory.guest_uid,
                    guest_gid: directory.guest_gid,
                    virtiofsd: &virtiofsd,
                    timeout,
                },
            )
            .map_err(refused)?
        } else {
            Share::start(
                directory.owner,
                &directory.source,
                directory.read_only,
                directory.guest_uid,
                directory.guest_gid,
                &virtiofsd,
                system,
            )
            .map_err(refused)?
        };
        attach.push(nestlet_vmm::FilesystemAttach {
            socket: share.take_endpoint().map_err(refused)?,
            tag: tag(index),
        });
        shares.push(share);
    }
    Ok((shares, attach))
}

/// A served directory, which only Linux hosts have.
#[cfg(not(target_os = "linux"))]
enum Share {}

#[cfg(not(target_os = "linux"))]
impl Share {
    fn is_alive(&mut self) -> io::Result<bool> {
        match *self {}
    }
}

#[cfg(not(target_os = "linux"))]
fn serve(
    directories: &[DirectoryMount],
    _: &dyn Backend,
    _: Option<&Path>,
    _: Duration,
) -> Result<(Vec<Share>, Vec<nestlet_vmm::FilesystemAttach>), BootFailure> {
    if directories.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    Err(BootFailure {
        message: NO_DIRECTORIES.into(),
        retained: None,
        network_unavailable: false,
    })
}

#[cfg(not(target_os = "linux"))]
const NO_DIRECTORIES: &str = "directory mounts need a Linux QEMU host";

/// `guest` once its volumes and directories are mounted; one that cannot be is stopped, and kept
/// only when that cannot be confirmed.
fn mounted(
    mut guest: Guest,
    volumes: &[VolumeMount],
    directories: &[DirectoryMount],
    remount: bool,
) -> Result<Box<dyn Instance>, BootFailure> {
    let mounting = (|| {
        if !volumes.is_empty() {
            guest_succeeds(&guest, &["/bin/sh", "-c", &mount_script(volumes)])
                .map_err(|status| format!("mount volumes: {}", status.message()))?;
        }
        guest
            .mount_directories(directories, remount)
            .map_err(|error| format!("mount directories: {error}"))
    })();
    let Err(message) = mounting else {
        return Ok(Box::new(guest));
    };
    Err(match guest.stop() {
        Ok(()) => BootFailure {
            message,
            retained: None,
            network_unavailable: false,
        },
        Err(cleanup) => BootFailure {
            message: format!("{message}; cleanup failed: {cleanup}"),
            retained: Some(Box::new(guest)),
            network_unavailable: false,
        },
    })
}

impl QemuRuntime {
    /// A restore resumes a guest that has its directories mounted already.
    fn launch(
        &self,
        disk: &Path,
        Origin { pin, restore }: Origin,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        mounts: Mounts<'_>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let remount = restore.is_some();
        let (shares, filesystems) = serve(
            mounts.directories,
            self.backend.as_ref(),
            self.qemu_img.as_deref(),
            timeout,
        )?;
        let guest = |workspace, shares| Guest(workspace, self.session.clone(), None, shares);
        let started = Workspace::start_system(SystemWorkspaceConfig {
            backend: faults::backend(self.backend.clone()),
            resources,
            system_disk: disk.to_owned(),
            disk_root: self.disk_root.clone(),
            run_root: Some(self.session.join("run")),
            pin,
            restore,
            network,
            volumes: mounts
                .volumes
                .iter()
                .map(|volume| volume.image.clone())
                .collect(),
            filesystems,
            startup_timeout: timeout,
            shutdown_timeout: faults::shutdown_timeout(SHUTDOWN_TIMEOUT),
        });
        let mut workspace = match started {
            Ok(workspace) => workspace,
            Err(error) => {
                return Err(BootFailure {
                    network_unavailable: error.network_unavailable,
                    message: error.to_string(),
                    retained: error
                        .pending
                        .map(|pending| Box::new(guest(*pending, shares)) as Box<dyn Instance>),
                });
            }
        };
        if let Err(error) = workspace.enable_control(timeout) {
            let message = format!("guest control: {error}");
            return Err(match workspace.stop() {
                Ok(()) => BootFailure {
                    message,
                    retained: None,
                    network_unavailable: false,
                },
                Err(cleanup) => BootFailure {
                    message: format!("{message}; cleanup failed: {cleanup}"),
                    retained: Some(Box::new(guest(workspace, shares))),
                    network_unavailable: false,
                },
            });
        }
        mounted(
            guest(workspace, shares),
            mounts.volumes,
            mounts.directories,
            remount,
        )
    }
}

impl Runtime for QemuRuntime {
    fn kill_processes(&self) -> io::Result<()> {
        kill_processes(&*self.backend)
    }

    fn use_scratch(&mut self, dir: &Path) {
        self.session = dir.to_owned();
    }

    fn limited(&self) -> Option<&'static str> {
        if cfg!(windows) {
            return Some("Windows");
        }
        // Virtualization.framework is the one backend with raw disks.
        (self.backend.disks().overlay_format() == crate::DiskFormat::Raw).then_some("macOS")
    }

    fn adopt(
        &self,
        kept: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
    ) -> io::Result<Box<dyn Instance>> {
        let instance = fs::read_dir(kept)?
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().starts_with("nestlet-"))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "a kept machine has no instance directory",
                )
            })?;
        let config = crate::WorkspaceConfig {
            resources,
            network,
            ..self.host.workspace_config()
        };
        let config = crate::WorkspaceConfig {
            backend: faults::backend(config.backend.clone()),
            shutdown_timeout: faults::shutdown_timeout(config.shutdown_timeout),
            ..config
        };
        let base = kept.join(KEPT_IMAGE);
        Workspace::adopt_stopped(config, &instance.path()).map(|w| {
            Box::new(Guest(w, self.session.clone(), Some(base), Vec::new())) as Box<dyn Instance>
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn copy_directory(&self, _: u32, _: &Path, _: &Path) -> io::Result<()> {
        self.directories()
    }

    #[cfg(target_os = "linux")]
    fn copy_directory(&self, owner: u32, source: &Path, destination: &Path) -> io::Result<()> {
        if let Some(storage) = self
            .backend
            .process_owner()
            .and_then(|process| process.root::<crate::RuntimeStorage>())
        {
            return crate::shared_volume::copy_in_storage(&storage, owner, source, destination);
        }
        copy_as_owner(owner, source, destination, crate::install::is_system())
    }

    #[cfg(not(target_os = "linux"))]
    fn directories(&self) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, NO_DIRECTORIES))
    }

    #[cfg(target_os = "linux")]
    fn directories(&self) -> io::Result<()> {
        if let (Some(owner), Some(qemu_img)) = (self.backend.process_owner(), &self.qemu_img) {
            return owner
                .engine_asset(&qemu_img.with_file_name("virtiofsd"))
                .map(|_| ());
        }
        crate::host::tool("virtiofsd", None)
            .map(|_| ())
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("directory mounts need virtiofsd: {error}"),
                )
            })
    }

    fn boot_image(
        &self,
        source: ImageSource<'_>,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        kept: Option<&Path>,
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let gone = |message: String| BootFailure {
            message,
            retained: None,
            network_unavailable: false,
        };
        // A miss boots a preparation guest first; `timeout` bounds only the machine's own boot.
        let mut disk = match source {
            ImageSource::Layout(layout) => self
                .host
                .prepare(layout)
                .map_err(|error| gone(format!("prepare image: {error}")))?
                .disk()
                .to_owned(),
            ImageSource::Disk(disk) => disk.to_owned(),
        };
        let (shares, filesystems) = serve(
            directories,
            self.backend.as_ref(),
            self.qemu_img.as_deref(),
            timeout,
        )?;
        let mut config = crate::WorkspaceConfig {
            resources,
            network,
            filesystems,
            startup_timeout: timeout,
            ..self.host.workspace_config()
        };
        if let Some(dir) = kept {
            // The overlays back onto links inside the machine's directory, so that neither a
            // cleared cache nor an upgraded guest takes their bases away.
            let root = dir.join(KEPT_ROOT);
            link(&config.base_image, &root)
                .map_err(|error| gone(format!("keep the root disk: {error}")))?;
            config.base_image = root;
            let image = dir.join(KEPT_IMAGE);
            let raw = self.backend.disks().overlay_format() == crate::DiskFormat::Raw;
            let kept = link(&disk, &image).and_then(|()| {
                // A raw disk is whole: it stands on no snapshot.
                match if raw { None } else { on_snapshot(&disk)? } {
                    Some(base) => link(&base, &dir.join(BASE)),
                    None => Ok(()),
                }
            });
            kept.map_err(|error| gone(format!("keep the image disk: {error}")))?;
            disk = image;
            config.run_root = Some(dir.to_owned());
        }
        let config = crate::WorkspaceConfig {
            backend: faults::backend(config.backend.clone()),
            shutdown_timeout: faults::shutdown_timeout(config.shutdown_timeout),
            ..config
        };
        match crate::host::start_workspace(config, &disk) {
            Ok(workspace) => mounted(
                Guest(workspace, self.session.clone(), Some(disk), shares),
                &[],
                directories,
                false,
            ),
            Err(error) => Err(BootFailure {
                network_unavailable: error.network_unavailable,
                message: error.to_string(),
                retained: error.pending.map(|w| {
                    Box::new(Guest(*w, self.session.clone(), Some(disk), shares))
                        as Box<dyn Instance>
                }),
            }),
        }
    }

    fn boot_system(
        &self,
        disk: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        volumes: &[VolumeMount],
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.launch(
            disk,
            Origin::default(),
            resources,
            network,
            Mounts {
                volumes,
                directories,
            },
            timeout,
        )
    }

    fn flatten_for_commit(
        &self,
        layout: &Path,
        overlay: &Path,
        base: &Path,
        top: &Path,
    ) -> io::Result<()> {
        let prepared = self
            .host
            .prepare(layout)
            .map_err(|error| io::Error::other(format!("prepare image: {error}")))?;
        for (source, target) in [(prepared.disk(), base), (overlay, top)] {
            self.qemu_img(
                &["convert", "-f", "qcow2", "-O", "raw"],
                &[source, target],
                Duration::MAX,
            )?;
        }
        Ok(())
    }

    fn flatten(&self, view: &Path, to: &Path, timeout: Duration) -> io::Result<()> {
        self.backend
            .disks()
            .convert_overlay(view, to.to_owned(), timeout)
            .map_err(|error| tool_failure(format!("{}: {}", error.stage, error.source)))
    }

    fn settle_image_disk(&self, dir: &Path, timeout: Duration) -> io::Result<()> {
        const NEW_BASE: [&str; 6] = ["rebase", "-f", "qcow2", "-F", "qcow2", "-b"];
        let disk = dir.join(DISK);
        let lower = dir.join(LOWER);
        let rebase = |base: &str, unsafely: bool| {
            let mut args = NEW_BASE.to_vec();
            args.push(base);
            args.extend(unsafely.then_some("-u"));
            self.qemu_img(&args, &[&disk], timeout)
        };
        if !lower.exists() {
            // The same base under its new name.
            return rebase(BASE, true);
        }
        rebase(LOWER, true)?;
        // Takes in what the lower disk changed, so that no snapshot depends on another.
        rebase(BASE, false)?;
        fs::remove_file(lower)
    }

    fn live_disk_capture(&self) -> bool {
        self.backend.live_disk_capture()
    }

    fn boot_view(
        &self,
        view: Arc<FrozenDisk>,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let path = view.path().to_owned();
        let origin = Origin {
            pin: Some(view),
            restore: None,
        };
        let mounts = Mounts {
            directories,
            ..Mounts::default()
        };
        self.launch(&path, origin, resources, network, mounts, timeout)
    }

    fn memory_checkpoint(&self) -> bool {
        self.backend.memory_checkpoint()
    }

    fn compatibility(&self) -> io::Result<Vec<(String, String)>> {
        self.backend.checkpoint_compatibility()
    }

    fn restore(
        &self,
        view: Arc<FrozenDisk>,
        image: MemoryImage,
        resources: MachineResources,
        directories: &[DirectoryMount],
        timeout: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let path = view.path().to_owned();
        let origin = Origin {
            pin: Some(view),
            restore: Some(image),
        };
        let mounts = Mounts {
            directories,
            ..Mounts::default()
        };
        self.launch(&path, origin, resources, None, mounts, timeout)
    }
}

/// The base of `disk` when it is the disk of a snapshot of an image machine.
fn on_snapshot(disk: &Path) -> io::Result<Option<PathBuf>> {
    let backing = crate::system_disks::backing_of(disk)?;
    Ok((backing.as_deref() == Some(Path::new(BASE))).then(|| disk.with_file_name(BASE)))
}

/// A booted workspace, the store root its frozen views live in, the disk it runs an image from
/// (none for a system disk), and the daemons that serve its directories. The daemons are the
/// last thing dropped, after the VM, and are released as soon as the VM has exited.
struct Guest(Workspace, PathBuf, Option<PathBuf>, Vec<Share>);

impl Guest {
    fn close_shares(&mut self, timeout: Duration) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            let started = std::time::Instant::now();
            let mut failure = None;
            for share in &mut self.3 {
                if let Err(error) = share.stop_owned(timeout.saturating_sub(started.elapsed()))
                    && failure.is_none()
                {
                    failure = Some(error);
                }
            }
            self.3.clear();
            if let Some(error) = failure {
                return Err(error);
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = timeout;
            self.3.clear();
        }
        Ok(())
    }
}

impl Guest {
    /// Mount `directories` by tag. They must all be served; a guest that was restored mounts
    /// them again over the daemons of this run.
    fn mount_directories(
        &mut self,
        directories: &[DirectoryMount],
        remount: bool,
    ) -> Result<(), String> {
        if directories.is_empty() {
            return Ok(());
        }
        for (share, directory) in self.3.iter_mut().zip(directories) {
            if !share.is_alive().map_err(|error| error.to_string())? {
                return Err(format!(
                    "the daemon serving {} is not running",
                    directory.guest_path
                ));
            }
        }
        // An image's file root belongs to the agent, which mounts beneath it itself: a guest
        // path is resolved confined to that root, and nothing of the image is run.
        if self.2.is_some() {
            let session = self
                .0
                .foreground_session()
                .map_err(|error| error.to_string())?;
            for (index, directory) in directories.iter().enumerate() {
                session
                    .mount_filesystem(
                        true,
                        &directory.guest_path,
                        &tag(index),
                        directory.read_only,
                        remount,
                    )
                    .map_err(|error| format!("{}: {error}", directory.guest_path))?;
            }
            return Ok(());
        }
        for command in directory_commands(directories, remount) {
            let run = self
                .run(false, command.clone(), DEFAULT_EXEC, DEFAULT_OUTPUT, &NEVER)
                .map_err(|error| format!("`{}`: {error}", command.join(" ")))?;
            if !matches!(run.status, ExitStatus::Code(0)) {
                return Err(format!(
                    "`{}` failed: {:?}: {}",
                    command.join(" "),
                    run.status,
                    String::from_utf8_lossy(&run.stderr.bytes).trim()
                ));
            }
        }
        Ok(())
    }

    /// Runs `argv` in the image's file root when `workspace`, else as guest root.
    fn run(
        &self,
        workspace: bool,
        argv: Vec<String>,
        timeout: Duration,
        max_output: usize,
        cancel: &AtomicBool,
    ) -> io::Result<Execution> {
        let stdout = Arc::new(Mutex::new(Capture::new(max_output)));
        let stderr = Arc::new(Mutex::new(Capture::new(max_output)));
        let sink = |capture: &Arc<Mutex<Capture>>| -> OutputCallback {
            let capture = capture.clone();
            Box::new(move |bytes| {
                capture.lock().unwrap().push(bytes);
                Ok(())
            })
        };
        let deadline = Instant::now() + timeout;
        let logs = LogMode::Callbacks {
            stdout: sink(&stdout),
            stderr: sink(&stderr),
        };
        let mut process = if workspace {
            // The image's own environment, directory and user apply.
            self.0.spawn_workspace(
                WorkspaceProcessRequest {
                    argv,
                    cwd: None,
                    env: Vec::new(),
                    user: None,
                    use_proxy: false,
                },
                logs,
                timeout,
            )?
        } else {
            self.0.spawn(
                ProcessRequest {
                    argv,
                    cwd: "/".into(),
                    env: vec![("PATH".into(), GUEST_PATH.into())],
                    use_proxy: false,
                },
                logs,
                timeout,
            )?
        };
        let outcome = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Some(outcome) = process.wait_deadline(left.min(CANCEL_POLL)) {
                break Some(outcome);
            }
            if cancel.load(Ordering::SeqCst) {
                let _ = process.stop(Duration::from_secs(5));
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "the caller went away",
                ));
            }
            if left <= CANCEL_POLL {
                break None;
            }
        };
        let status = match outcome {
            Some(ProcessOutcome::Exited(status)) => status,
            Some(ProcessOutcome::OutputFailure(message)) => {
                return Err(io::Error::other(format!("output incomplete: {message}")));
            }
            Some(ProcessOutcome::Uncertain(message)) => {
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, message));
            }
            None => {
                let _ = process.stop(Duration::from_secs(5));
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the command exceeded its timeout",
                ));
            }
        };
        let take = |capture: Arc<Mutex<Capture>>| {
            let mut capture = capture.lock().unwrap();
            Capture {
                bytes: std::mem::take(&mut capture.bytes),
                truncated: capture.truncated,
                cap: capture.cap,
            }
        };
        Ok(Execution {
            status,
            stdout: take(stdout),
            stderr: take(stderr),
        })
    }
}

impl Instance for Guest {
    fn exec(
        &self,
        argv: Vec<String>,
        timeout: Duration,
        max_output: usize,
        cancel: &AtomicBool,
    ) -> io::Result<Execution> {
        self.run(self.2.is_some(), argv, timeout, max_output, cancel)
    }

    fn read_file(&self, path: &str, max: u64) -> io::Result<Vec<u8>> {
        let session = self.0.foreground_session()?;
        files::read(&session, self.2.is_some(), path, max)
    }

    fn write_file(&self, path: &str, mode: u32, data: Vec<u8>) -> io::Result<u64> {
        let session = self.0.foreground_session()?;
        files::write(&session, self.2.is_some(), path, mode, data)
    }

    fn copy_image_disk(&mut self, to: &Path, timeout: Duration) -> io::Result<()> {
        if self.2.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the machine does not run an image",
            ));
        }
        // As guest root, outside the image, which need not hold a `sync` of its own.
        let mut process = self.0.spawn(
            ProcessRequest {
                argv: vec!["/agent".into(), "sync".into()],
                cwd: "/".into(),
                env: Vec::new(),
                use_proxy: false,
            },
            LogMode::Ignore,
            timeout,
        )?;
        match process.wait_deadline(timeout) {
            Some(ProcessOutcome::Exited(ExitStatus::Code(0))) => {}
            _ => {
                return Err(io::Error::other(
                    "the guest agent could not flush the disk; rebuild the boot assets with a current agent",
                ));
            }
        }
        self.0.copy_workspace_disk(to, timeout)
    }

    fn export_image_disk(&mut self, dir: &Path, timeout: Duration) -> io::Result<()> {
        let base = self.2.clone().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "the machine does not run an image",
            )
        })?;
        match on_snapshot(&base)? {
            Some(image) => {
                link(&image, &dir.join(BASE))?;
                link(&base, &dir.join(LOWER))?;
            }
            None => link(&base, &dir.join(BASE))?,
        }
        self.copy_image_disk(&dir.join(DISK), timeout)
    }

    fn shutdown(&mut self, timeout: Duration) -> io::Result<()> {
        let started = std::time::Instant::now();
        self.0.shutdown_graceful(timeout)?;
        self.close_shares(timeout.saturating_sub(started.elapsed()))
    }

    fn seal(
        &mut self,
        store: &SystemDiskStore,
        id: &str,
        parent: &str,
        timeout: Duration,
    ) -> io::Result<DiskManifest> {
        self.0.seal(store, id, parent, timeout)
    }

    fn capture(&mut self, timeout: Duration) -> io::Result<Arc<FrozenDisk>> {
        self.0.capture_disk(&self.1, timeout)
    }

    fn checkpoint(&mut self, directory: &Path, timeout: Duration) -> io::Result<Checkpoint> {
        self.0.checkpoint(&self.1, directory, timeout)
    }

    fn freeze_stopped(&mut self) -> io::Result<Arc<FrozenDisk>> {
        self.0.freeze_stopped_disk(&self.1)
    }

    fn keep(&mut self) -> io::Result<()> {
        self.0.keep()
    }

    fn restartable(&self) -> bool {
        self.0.can_restart()
    }

    fn restart(&mut self, timeout: Duration) -> io::Result<()> {
        self.0.restart(timeout)
    }

    fn stop(&mut self) -> io::Result<()> {
        self.0.stop()?;
        self.close_shares(Duration::from_secs(3))
    }

    fn running(&mut self) -> bool {
        let running = self.0.is_running().unwrap_or(true);
        if !running {
            self.3.clear();
        }
        running
    }

    fn exited(&mut self) -> bool {
        let exited = matches!(self.0.is_running(), Ok(false));
        if exited {
            self.3.clear();
        }
        exited
    }

    fn lan(&self) -> io::Result<Arc<dyn network::Lan>> {
        network::GuestLan::of(self.0.foreground_session()?)
    }

    fn metrics_session(&self) -> Option<Arc<crate::control::GuestSession>> {
        self.0.foreground_session().ok()
    }

    fn processes(&self) -> io::Result<Arc<dyn ProcessHost>> {
        Ok(Arc::new(process::GuestProcesses {
            session: self.0.foreground_session()?,
            image: self.2.is_some(),
        }))
    }
}
