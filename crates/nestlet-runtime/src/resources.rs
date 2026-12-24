use nestlet_vmm::ManagedChild;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use nestlet_vmm::macos_bundle::Bundle;
use nestlet_vmm::sys::{self, LocalListener, LocalStream, PrivateFile};
use nestlet_vmm::{Backend, DiskStore, ImageError, MacOsInstance};

#[cfg(windows)]
use crate::flock::{Locked, try_lock};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(0);

/// An error preparing an instance, including any failure to remove its resources.
#[derive(Debug)]
pub struct PreparationError {
    stage: &'static str,
    path: PathBuf,
    source: io::Error,
    cleanup: Option<io::Error>,
    unverified: bool,
    pending: Option<Box<(ManagedChild, OwnedDirectory)>>,
    removal: Option<Box<Removal>>,
}

#[derive(Debug)]
struct Removal {
    directory: OwnedDirectory,
    worker: Option<Receiver<io::Result<()>>>,
}

impl PreparationError {
    /// Retry incomplete cleanup without blocking on the image helper or filesystem.
    /// Returns `WouldBlock` while the owned child or removal worker is still running.
    pub fn retry_cleanup(&mut self) -> io::Result<()> {
        if self.unverified {
            return Err(io::Error::other(format!(
                "directory ownership could not be confirmed; resources retained at {}",
                self.path.display()
            )));
        }
        if let Some((child, directory)) = self.pending.as_deref_mut() {
            if child.try_wait()?.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "image helper is still running",
                ));
            }
            self.removal = Some(Box::new(Removal {
                directory: directory.clone(),
                worker: None,
            }));
            self.pending = None;
        }
        if let Some(Removal { directory, worker }) = self.removal.as_deref_mut() {
            if worker.is_none() {
                *worker = Some(remove_in_background(directory.clone()));
            }
            match worker.as_ref().unwrap().try_recv() {
                Ok(Ok(())) => self.removal = None,
                Ok(Err(error)) => {
                    *worker = None;
                    return Err(error);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "resource removal is still running",
                    ));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(io::Error::other("resource removal worker disconnected"));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct OwnedDirectory {
    path: PathBuf,
    handle: Arc<File>,
    #[cfg(target_os = "linux")]
    storage: Option<(Arc<crate::RuntimeStorage>, PathBuf)>,
}

/// Whether `path` itself, and no link, is still the directory open as `handle`.
pub(crate) fn is_directory(handle: &File, path: &Path) -> io::Result<bool> {
    Ok(fs::symlink_metadata(path)?.is_dir() && sys::file_id(handle)? == sys::path_id(path)?)
}

impl OwnedDirectory {
    fn remove(&self) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some((storage, relative)) = &self.storage {
            if sys::file_id(&self.handle)? != sys::file_id(&storage.open_dir(relative)?)? {
                return Err(io::Error::other(
                    "directory ownership could not be confirmed",
                ));
            }
            return storage.remove_tree(relative);
        }
        let remove = || {
            let same = is_directory(&self.handle, &self.path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("directory ownership could not be confirmed: {error}"),
                )
            })?;
            if !same {
                return Err(io::Error::other(
                    "directory ownership could not be confirmed",
                ));
            }
            // Exclusive use is required: identity verification and removal are not atomic.
            fs::remove_dir_all(&self.path)
        };
        remove().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("remove {}: {error}", self.path.display()),
            )
        })
    }
}

fn remove_in_background(directory: OwnedDirectory) -> Receiver<io::Result<()>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(directory.remove());
    });
    receiver
}

impl fmt::Display for PreparationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}): {}",
            self.stage,
            self.path.display(),
            self.source
        )?;
        if let Some(cleanup) = &self.cleanup {
            write!(f, "; cleanup failed: {cleanup}")?;
        }
        if let Some((_, directory)) = self.pending.as_deref() {
            write!(
                f,
                "; child termination unconfirmed; resources retained at {}",
                directory.path.display()
            )?;
        }
        if let Some(Removal { directory, .. }) = self.removal.as_deref() {
            write!(f, "; cleanup incomplete at {}", directory.path.display())?;
        }
        Ok(())
    }
}

impl Error for PreparationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.source)
    }
}

/// Where a Windows machine has its sockets when their paths in its own directory do not fit an
/// address, as those of a kept machine never do: a child inherits no socket there.
#[cfg(windows)]
#[derive(Debug)]
struct SocketDirectory(PathBuf);

#[cfg(windows)]
impl SocketDirectory {
    fn new() -> io::Result<Self> {
        static ROOT: std::sync::Mutex<Option<(PathBuf, Locked)>> = std::sync::Mutex::new(None);
        let mut root = ROOT.lock().unwrap_or_else(|error| error.into_inner());
        let (root, _) = match &mut *root {
            Some(root) => root,
            None => root.insert(Self::root(&crate::install::state_dir()?.join("run"))?),
        };
        let id = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
        let path = root.join(id.to_string());
        sys::create_private_dir(&path)?;
        Ok(Self(path))
    }

    /// The directory of this process in `run`, with the lock that says the process is alive.
    /// Removes those of the processes that are not.
    fn root(run: &Path) -> io::Result<(PathBuf, Locked)> {
        sys::create_private_dir_all(run)?;
        for entry in fs::read_dir(run)? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "lock")
                && let Ok(file) = File::open(&path)
                && let Ok(Some(_dead)) = try_lock(file)
            {
                let _ = fs::remove_dir_all(path.with_extension(""));
                let _ = fs::remove_file(&path);
            }
        }
        let path = run.join(std::process::id().to_string());
        let lock = Locked::exclusive(
            fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .private()
                .open(path.with_extension("lock"))?,
        )?;
        // Left by a dead process that had this id.
        let _ = fs::remove_dir_all(&path);
        sys::create_private_dir(&path)?;
        Ok((path, lock))
    }
}

#[cfg(windows)]
impl Drop for SocketDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Resources owned by one instance. This is an unstable workspace-internal API.
///
/// The caller must stop and reap any child using these resources before cleanup
/// or dropping this value. Drop is best effort; use `cleanup` to observe errors.
#[derive(Debug)]
pub struct Resources {
    directory: OwnedDirectory,
    listener: Option<LocalListener>,
    /// Holds the sockets instead of `directory`.
    #[cfg(windows)]
    sockets: Option<SocketDirectory>,
    workspace_overlay: Option<PathBuf>,
    /// The workspace disk has no backing image, so it can be published as it is.
    independent: bool,
    /// Files of a macOS instance, when this is one.
    macos: Option<MacOsInstance>,
    /// Private UEFI variable store of a system disk instance.
    firmware_vars: Option<PathBuf>,
    /// Extension of the disk files, from the backend's overlay format.
    disk_extension: &'static str,
    /// Where the machine now writes after a live capture; the overlay otherwise.
    top: Option<PathBuf>,
    /// Frozen views the live disk chain depends on. Declared last so the names outlive the
    /// directory cleanup of a stopped machine.
    pins: Vec<Arc<crate::FrozenDisk>>,
    cleaned: bool,
}

impl Resources {
    /// Create a private directory, a listening control socket, and a writable overlay.
    /// `base` must be a compatible backing image.
    /// The timeout bounds image creation; termination confirmation gets one extra second.
    pub fn prepare(
        disks: &dyn DiskStore,
        base: &Path,
        timeout: Duration,
    ) -> Result<Self, PreparationError> {
        Self::prepare_with_workspace(disks, base, None, false, None, timeout)
    }

    /// `independent` asks for a workspace disk without a backing image, to publish later. It
    /// is made by copying the base, so it suits only a small one.
    pub(crate) fn prepare_with_workspace(
        disks: &dyn DiskStore,
        base: &Path,
        workspace_base: Option<&Path>,
        independent: bool,
        run_root: Option<&Path>,
        timeout: Duration,
    ) -> Result<Self, PreparationError> {
        #[cfg(target_os = "linux")]
        let confined = disks
            .process_owner()
            .and_then(|owner| owner.root::<crate::RuntimeStorage>())
            .is_some();
        #[cfg(not(target_os = "linux"))]
        let confined = false;
        let workspace_base = workspace_base
            .map(|path| {
                (if confined {
                    Ok(path.to_owned())
                } else {
                    sys::canonicalize(path)
                })
                .map_err(|source| PreparationError {
                    stage: "resolve workspace image",
                    path: path.to_owned(),
                    source,
                    cleanup: None,
                    unverified: false,
                    pending: None,
                    removal: None,
                })
            })
            .transpose()?;
        let base = (if confined {
            Ok(base.to_owned())
        } else {
            sys::canonicalize(base)
        })
        .map_err(|source| PreparationError {
            stage: "resolve base image",
            path: base.to_owned(),
            source,
            cleanup: None,
            unverified: false,
            pending: None,
            removal: None,
        })?;
        let extension = disks.overlay_format().extension();
        Self::prepare_in_new_directory(
            extension,
            run_root,
            timeout,
            disks.process_owner(),
            |resources| {
                resources.prepare_files(
                    disks,
                    &base,
                    workspace_base.as_deref(),
                    independent,
                    timeout,
                )
            },
        )
    }

    /// Create a private directory, a listening control socket and the per-instance files of
    /// a macOS guest cloned from a verified `bundle`. The timeout bounds removal of a
    /// failed preparation.
    pub(crate) fn prepare_macos(
        backend: &dyn Backend,
        bundle: &Bundle,
        timeout: Duration,
    ) -> Result<Self, PreparationError> {
        Self::prepare_in_new_directory("img", None, timeout, None, |resources| {
            resources.bind_control_socket()?;
            let instance = backend.prepare_macos_instance(bundle, resources.directory())?;
            resources.macos = Some(instance);
            Ok(())
        })
    }

    /// Create a private directory, a control socket, a writable overlay on the verified
    /// system `disk` and a private copy of the firmware variable store.
    pub(crate) fn prepare_system(
        backend: &dyn Backend,
        disk: &Path,
        run_root: Option<&Path>,
        timeout: Duration,
    ) -> Result<Self, PreparationError> {
        let extension = backend.disks().overlay_format().extension();
        Self::prepare_in_new_directory(
            extension,
            run_root,
            timeout,
            backend.process_owner(),
            |resources| {
                let firmware = backend.firmware().ok_or_else(|| ImageError {
                    stage: "locate firmware",
                    path: disk.to_owned(),
                    source: io::Error::new(
                        io::ErrorKind::Unsupported,
                        "backend declares no firmware",
                    ),
                    child: None,
                    cleanup: None,
                })?;
                resources.bind_control_socket()?;
                backend
                    .disks()
                    .create_overlay(disk, resources.overlay_path(), timeout)?;
                let vars = resources.directory.path.join("vars.fd");
                let copy = || -> io::Result<()> {
                    #[cfg(target_os = "linux")]
                    if let Some((storage, relative)) = &resources.directory.storage {
                        let owner = backend.process_owner().ok_or_else(|| {
                            io::Error::other("embedded firmware needs a process owner")
                        })?;
                        use std::io::Write;
                        use std::os::unix::fs::FileExt;
                        let source = owner.engine_asset(&firmware.vars_template)?;
                        let mut target = storage.open_file(
                            &relative.join("vars.fd"),
                            crate::StorageFileMode::CreateNew,
                        )?;
                        let mut offset = 0;
                        let mut buffer = [0; 65536];
                        loop {
                            let count = source.read_at(&mut buffer, offset)?;
                            if count == 0 {
                                break;
                            }
                            target.write_all(&buffer[..count])?;
                            offset += count as u64;
                        }
                        return Ok(());
                    }
                    let mut source = File::open(&firmware.vars_template)?;
                    let mut target = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .private()
                        .open(&vars)?;
                    io::copy(&mut source, &mut target).map(|_| ())
                };
                copy().map_err(|source| ImageError {
                    stage: "copy firmware variables",
                    path: vars.clone(),
                    source,
                    child: None,
                    cleanup: None,
                })?;
                resources.firmware_vars = Some(vars);
                Ok(())
            },
        )
    }

    /// Take over the instance directory of a machine a previous host kept: its overlays are
    /// already there. Binds a fresh control socket (the old file is stale) and marks the
    /// directory as this host's.
    pub(crate) fn adopt(directory: &Path, disk_extension: &'static str) -> io::Result<Self> {
        let handle = sys::open_dir(directory)?;
        let mut resources = Self {
            directory: OwnedDirectory {
                path: directory.to_owned(),
                handle: Arc::new(handle),
                #[cfg(target_os = "linux")]
                storage: None,
            },
            listener: None,
            #[cfg(windows)]
            sockets: None,
            workspace_overlay: None,
            independent: false,
            disk_extension,
            macos: None,
            firmware_vars: None,
            top: None,
            pins: Vec::new(),
            cleaned: true,
        };
        let missing = |what: &str, path: &Path| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "the {what} of a kept machine is missing: {}",
                    path.display()
                ),
            )
        };
        let overlay = resources.overlay_path();
        if !overlay.is_file() {
            return Err(missing("root disk", &overlay));
        }
        let workspace = directory.join(format!("workspace.{disk_extension}"));
        if !workspace.is_file() {
            return Err(missing("workspace disk", &workspace));
        }
        resources.workspace_overlay = Some(workspace);
        match fs::remove_file(resources.socket_path()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        nestlet_vmm::orphans::claim(directory)?;
        resources
            .bind_control_socket()
            .map_err(|error| error.source)?;
        // From here the directory is this value's to remove, as after a preparation.
        resources.cleaned = false;
        Ok(resources)
    }

    pub(crate) fn firmware_vars(&self) -> Option<&Path> {
        self.firmware_vars.as_deref()
    }

    /// The file the running machine currently writes to.
    pub(crate) fn current_top(&self) -> PathBuf {
        self.top.clone().unwrap_or_else(|| self.overlay_path())
    }

    pub(crate) fn captured(&self) -> bool {
        !self.pins.is_empty()
    }

    pub(crate) fn last_pin(&self) -> Option<Arc<crate::FrozenDisk>> {
        self.pins.last().cloned()
    }

    /// Keep a frozen view alive for as long as this machine's disk chain passes through it.
    pub(crate) fn hold(&mut self, frozen: Arc<crate::FrozenDisk>) {
        self.pins.push(frozen);
    }

    pub(crate) fn pin(&mut self, top: PathBuf, frozen: Arc<crate::FrozenDisk>) {
        self.top = Some(top);
        self.pins.push(frozen);
    }

    /// Create the instance directory, run `populate` in it and, on failure, remove it again.
    fn prepare_in_new_directory(
        disk_extension: &'static str,
        run_root: Option<&Path>,
        timeout: Duration,
        owner: Option<&Arc<nestlet_vmm::ProcessOwner>>,
        populate: impl FnOnce(&mut Resources) -> Result<(), ImageError>,
    ) -> Result<Self, PreparationError> {
        #[cfg(target_os = "linux")]
        if let Some(storage) = owner.and_then(|owner| owner.root::<crate::RuntimeStorage>()) {
            let root = if let Some(run_root) = run_root {
                let relative = storage
                    .relative_path(run_root)
                    .and_then(|relative| {
                        storage.create_dir_all(relative)?;
                        Ok(relative.to_owned())
                    })
                    .map_err(|source| PreparationError {
                        stage: "resolve instance root",
                        path: run_root.to_owned(),
                        source,
                        cleanup: None,
                        unverified: false,
                        pending: None,
                        removal: None,
                    })?;
                Some(relative)
            } else {
                None
            };
            let directory = loop {
                let id = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
                let name = format!("nestlet-{}-{id}", std::process::id());
                let relative = root
                    .as_ref()
                    .map_or_else(|| PathBuf::from(&name), |root| root.join(&name));
                let path = storage
                    .logical_path(&relative)
                    .map_err(|source| PreparationError {
                        stage: "resolve instance directory",
                        path: relative.clone(),
                        source,
                        cleanup: None,
                        unverified: false,
                        pending: None,
                        removal: None,
                    })?;
                match storage.create_dir(&relative) {
                    Ok(()) => {
                        let handle =
                            storage
                                .open_dir(&relative)
                                .map_err(|source| PreparationError {
                                    stage: "open instance directory",
                                    path: path.clone(),
                                    source,
                                    cleanup: storage.remove_tree(&relative).err(),
                                    unverified: false,
                                    pending: None,
                                    removal: None,
                                })?;
                        break OwnedDirectory {
                            path,
                            handle: Arc::new(handle),
                            storage: Some((storage, relative)),
                        };
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(source) => {
                        return Err(PreparationError {
                            stage: "create instance directory",
                            path,
                            source,
                            cleanup: None,
                            unverified: false,
                            pending: None,
                            removal: None,
                        });
                    }
                }
            };
            return Self::populate_directory(disk_extension, timeout, directory, populate);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = owner;
        let base = run_root.map_or_else(std::env::temp_dir, Path::to_owned);
        let root = sys::create_private_dir_all(&base)
            .and_then(|()| sys::canonicalize(&base))
            .map_err(|source| PreparationError {
                stage: "resolve instance root",
                path: base.clone(),
                source,
                cleanup: None,
                unverified: false,
                pending: None,
                removal: None,
            })?;
        let directory = loop {
            let id = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("nestlet-{}-{id}", std::process::id()));
            match sys::create_private_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(source) => {
                    return Err(PreparationError {
                        stage: "create instance directory",
                        path,
                        source,
                        cleanup: None,
                        unverified: false,
                        pending: None,
                        removal: None,
                    });
                }
            }
        };
        let handle = sys::open_dir(&directory).map_err(|source| PreparationError {
            stage: "open instance directory",
            path: directory.clone(),
            source,
            cleanup: Some(io::Error::other(
                "directory ownership could not be confirmed; resources retained",
            )),
            unverified: true,
            pending: None,
            removal: None,
        })?;
        let directory = OwnedDirectory {
            path: directory,
            handle: Arc::new(handle),
            #[cfg(target_os = "linux")]
            storage: None,
        };
        Self::populate_directory(disk_extension, timeout, directory, populate)
    }

    fn populate_directory(
        disk_extension: &'static str,
        timeout: Duration,
        directory: OwnedDirectory,
        populate: impl FnOnce(&mut Resources) -> Result<(), ImageError>,
    ) -> Result<Self, PreparationError> {
        let mut resources = Self {
            directory,
            listener: None,
            #[cfg(windows)]
            sockets: None,
            workspace_overlay: None,
            independent: false,
            disk_extension,
            macos: None,
            firmware_vars: None,
            top: None,
            pins: Vec::new(),
            cleaned: false,
        };
        #[cfg(target_os = "linux")]
        let embedded = resources.directory.storage.is_some();
        #[cfg(not(target_os = "linux"))]
        let embedded = false;
        let claimed = if embedded {
            Ok(())
        } else {
            nestlet_vmm::orphans::claim(&resources.directory.path)
        }
        .map_err(|source| ImageError {
            stage: "record instance owner",
            path: resources.directory.path.clone(),
            source,
            child: None,
            cleanup: None,
        });
        match claimed.and_then(|()| populate(&mut resources)) {
            Ok(()) => Ok(resources),
            Err(ImageError {
                stage,
                path,
                source,
                child,
                mut cleanup,
            }) => {
                resources.listener.take();
                resources.cleaned = true;
                let directory = resources.directory.clone();
                let mut removal = None;
                let pending = if let Some(child) = child {
                    Some(Box::new((child, directory)))
                } else {
                    let receiver = remove_in_background(directory.clone());
                    match receiver.recv_timeout(timeout) {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            cleanup = Some(match cleanup {
                                Some(first) => io::Error::other(format!("{first}; {error}")),
                                None => error,
                            });
                            removal = Some(Removal {
                                directory,
                                worker: None,
                            });
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let error = io::Error::new(
                                io::ErrorKind::TimedOut,
                                format!("remove {} timed out", directory.path.display()),
                            );
                            cleanup = Some(match cleanup {
                                Some(first) => io::Error::other(format!("{first}; {error}")),
                                None => error,
                            });
                            removal = Some(Removal {
                                directory,
                                worker: Some(receiver),
                            });
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            cleanup = Some(io::Error::other(format!(
                                "removal worker disconnected for {}",
                                directory.path.display()
                            )));
                            removal = Some(Removal {
                                directory,
                                worker: Some(receiver),
                            });
                        }
                    }
                    None
                };
                Err(PreparationError {
                    stage,
                    path,
                    source,
                    cleanup,
                    unverified: false,
                    pending,
                    removal: removal.map(Box::new),
                })
            }
        }
    }

    fn prepare_files(
        &mut self,
        disks: &dyn DiskStore,
        base: &Path,
        workspace_base: Option<&Path>,
        independent: bool,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        self.bind_control_socket()?;
        disks.create_overlay(base, self.overlay_path(), timeout)?;
        if let Some(base) = workspace_base {
            let overlay = self
                .directory
                .path
                .join(format!("workspace.{}", self.disk_extension));
            let failed = |source| ImageError {
                stage: "copy workspace image",
                path: base.to_owned(),
                source,
                child: None,
                cleanup: None,
            };
            self.independent = independent
                && disks.overlay_format() == crate::DiskFormat::Qcow2
                && self.is_plain_qcow2(base).map_err(failed)?;
            if self.independent {
                self.copy_new_file(base, &overlay).map_err(failed)?;
            } else {
                disks.create_overlay(base, overlay.clone(), timeout)?;
            }
            self.workspace_overlay = Some(overlay);
        }
        Ok(())
    }

    fn bind_control_socket(&mut self) -> Result<(), ImageError> {
        if self.private_control() {
            return Ok(());
        }
        #[cfg(windows)]
        if !nestlet_vmm::fits_socket_address(&self.socket_path()) {
            self.sockets = Some(SocketDirectory::new().map_err(|source| ImageError {
                stage: "create socket directory",
                path: self.socket_path(),
                source,
                child: None,
                cleanup: None,
            })?);
        }
        let socket = self.socket_path();
        let bound = if nestlet_vmm::fits_socket_address(&socket) {
            LocalListener::bind(&socket)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the path has {} bytes and a socket of this system takes {}: use a shorter directory for machines",
                    socket.as_os_str().len(),
                    sys::SOCKET_PATH_BYTES - 1
                ),
            ))
        };
        self.listener = Some(bound.map_err(|source| ImageError {
            stage: "bind control socket",
            path: socket,
            source,
            child: None,
            cleanup: None,
        })?);
        Ok(())
    }

    pub(crate) fn macos_instance(&self) -> Option<&MacOsInstance> {
        self.macos.as_ref()
    }

    pub(crate) fn workspace_overlay(&self) -> Option<&Path> {
        self.workspace_overlay.as_deref()
    }

    pub(crate) fn independent_workspace(&self) -> bool {
        self.independent
    }

    /// Whether a copy of this file is a complete qcow2 image: neither a backing image nor an
    /// external data file, which an incompatible feature bit announces.
    fn is_plain_qcow2(&self, path: &Path) -> io::Result<bool> {
        use std::io::Read;
        let mut header = Vec::new();
        self.open_source(path)?.take(80).read_to_end(&mut header)?;
        Ok(header.len() == 80
            && header[..8] == *b"QFI\xfb\0\0\0\x03"
            && header[8..16] == [0; 8]
            && header[72..80] == [0; 8])
    }

    fn open_source(&self, path: &Path) -> io::Result<File> {
        #[cfg(target_os = "linux")]
        if let Some((storage, _)) = &self.directory.storage {
            return storage.open_file(storage.relative_path(path)?, crate::StorageFileMode::Read);
        }
        File::open(path)
    }

    /// The private directory owned by this instance.
    pub fn directory(&self) -> &Path {
        &self.directory.path
    }
    /// The instance's writable image, in the backend's overlay format.
    pub fn overlay_path(&self) -> PathBuf {
        self.directory
            .path
            .join(format!("overlay.{}", self.disk_extension))
    }
    /// The instance's Unix control socket path. The other sockets of the machine are next to it.
    pub fn socket_path(&self) -> PathBuf {
        #[cfg(windows)]
        if let Some(sockets) = &self.sockets {
            return sockets.0.join("control.sock");
        }
        self.directory.path.join("control.sock")
    }
    /// The bound control listener, available until cleanup is attempted.
    pub fn listener(&self) -> Option<&LocalListener> {
        self.listener.as_ref()
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn storage(&self) -> Option<Arc<crate::RuntimeStorage>> {
        self.directory
            .storage
            .as_ref()
            .map(|(storage, _)| storage.clone())
    }

    /// Whether the VM process inherits a connected control channel, for want of a usable socket
    /// path. Windows shares no connected pair with another process.
    pub(crate) fn private_control(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.directory.storage.is_some() {
            return true;
        }
        cfg!(unix) && !nestlet_vmm::fits_socket_address(&self.socket_path())
    }

    pub(crate) fn create_private_dir(&self, path: &Path) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some((storage, _)) = &self.directory.storage {
            return storage.create_dir(storage.relative_path(path)?);
        }
        sys::create_private_dir(path)
    }

    pub(crate) fn create_private_file(&self, path: &Path) -> io::Result<File> {
        #[cfg(target_os = "linux")]
        if let Some((storage, _)) = &self.directory.storage {
            return storage.open_file(
                storage.relative_path(path)?,
                crate::StorageFileMode::CreateNew,
            );
        }
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .private()
            .open(path)
    }

    pub(crate) fn remove_private(&self, path: &Path, directory: bool) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some((storage, _)) = &self.directory.storage {
            return storage.remove_tree(storage.relative_path(path)?);
        }
        if directory {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
    }

    pub(crate) fn copy_new_file(&self, source: &Path, destination: &Path) -> io::Result<()> {
        let mut input = self.open_source(source)?;
        let mut output = self.create_private_file(destination)?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()
    }

    pub(crate) fn restore_firmware(&self, source: &Path, target: &Path) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some((storage, _)) = &self.directory.storage {
            let mut input =
                storage.open_file(storage.relative_path(source)?, crate::StorageFileMode::Read)?;
            let mut output = storage.open_file(
                storage.relative_path(target)?,
                crate::StorageFileMode::Write,
            )?;
            output.set_len(0)?;
            io::copy(&mut input, &mut output)?;
            return Ok(());
        }
        fs::copy(source, target)?;
        Ok(())
    }

    pub(crate) fn control_pair(&self) -> io::Result<Option<(LocalStream, LocalStream)>> {
        #[cfg(unix)]
        if self.private_control() {
            return LocalStream::pair().map(Some);
        }
        Ok(None)
    }
    /// Close the listener, and remove its directory if it is not the instance's.
    fn close_sockets(&mut self) {
        self.listener.take();
        #[cfg(windows)]
        self.sockets.take();
    }
    pub(crate) fn retain_directory(&mut self) {
        self.close_sockets();
        self.cleaned = true;
    }
    /// Remove owned files after the caller has stopped and reaped its child.
    /// A failed cleanup may be retried; success is idempotent.
    pub fn cleanup(&mut self) -> io::Result<()> {
        if !self.cleaned {
            self.close_sockets();
            self.directory.remove()?;
            self.cleaned = true;
        }
        Ok(())
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.cleanup();
        }
    }
}
