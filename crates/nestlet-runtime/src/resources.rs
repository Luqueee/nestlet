use std::error::Error;
use std::fmt;
use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use nestlet_vmm::macos_bundle::Bundle;
use nestlet_vmm::{Backend, DiskStore, ImageError, MacOsInstance};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(0);

/// An error preparing an instance, including any failure to remove its resources.
#[derive(Debug)]
pub struct PreparationError {
    stage: &'static str,
    path: PathBuf,
    source: io::Error,
    cleanup: Option<io::Error>,
    unverified: bool,
    pending: Option<Box<(Child, OwnedDirectory)>>,
    removal: Option<(OwnedDirectory, Option<Receiver<io::Result<()>>>)>,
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
            self.removal = Some((directory.clone(), None));
            self.pending = None;
        }
        if let Some((directory, worker)) = &mut self.removal {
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
}

impl OwnedDirectory {
    fn remove(&self) -> io::Result<()> {
        let remove = || {
            let unconfirmed = |error: io::Error| {
                io::Error::new(
                    error.kind(),
                    format!("directory ownership could not be confirmed: {error}"),
                )
            };
            let original = self.handle.metadata().map_err(unconfirmed)?;
            let current = fs::symlink_metadata(&self.path).map_err(unconfirmed)?;
            if !current.is_dir()
                || original.dev() != current.dev()
                || original.ino() != current.ino()
            {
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
        if let Some((directory, _)) = &self.removal {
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

/// Resources owned by one instance. This is an unstable workspace-internal API.
///
/// The caller must stop and reap any child using these resources before cleanup
/// or dropping this value. Drop is best effort; use `cleanup` to observe errors.
#[derive(Debug)]
pub struct Resources {
    directory: OwnedDirectory,
    listener: Option<UnixListener>,
    workspace_overlay: Option<PathBuf>,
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
        Self::prepare_with_workspace(disks, base, None, None, timeout)
    }

    pub(crate) fn prepare_with_workspace(
        disks: &dyn DiskStore,
        base: &Path,
        workspace_base: Option<&Path>,
        run_root: Option<&Path>,
        timeout: Duration,
    ) -> Result<Self, PreparationError> {
        let workspace_base = workspace_base
            .map(|path| {
                fs::canonicalize(path).map_err(|source| PreparationError {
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
        let base = fs::canonicalize(base).map_err(|source| PreparationError {
            stage: "resolve base image",
            path: base.to_owned(),
            source,
            cleanup: None,
            unverified: false,
            pending: None,
            removal: None,
        })?;
        let extension = disks.overlay_format().extension();
        Self::prepare_in_new_directory(extension, run_root, timeout, |resources| {
            resources.prepare_files(disks, &base, workspace_base.as_deref(), timeout)
        })
    }

    /// Create a private directory, a listening control socket and the per-instance files of
    /// a macOS guest cloned from a verified `bundle`. The timeout bounds removal of a
    /// failed preparation.
    pub(crate) fn prepare_macos(
        backend: &dyn Backend,
        bundle: &Bundle,
        timeout: Duration,
    ) -> Result<Self, PreparationError> {
        Self::prepare_in_new_directory("img", None, timeout, |resources| {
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
        Self::prepare_in_new_directory(extension, run_root, timeout, |resources| {
            let firmware = backend.firmware().ok_or_else(|| ImageError {
                stage: "locate firmware",
                path: disk.to_owned(),
                source: io::Error::new(io::ErrorKind::Unsupported, "backend declares no firmware"),
                child: None,
                cleanup: None,
            })?;
            resources.bind_control_socket()?;
            backend
                .disks()
                .create_overlay(disk, resources.overlay_path(), timeout)?;
            let vars = resources.directory.path.join("vars.fd");
            let copy = || -> io::Result<()> {
                use std::os::unix::fs::OpenOptionsExt;
                let mut source = File::open(&firmware.vars_template)?;
                let mut target = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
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
        })
    }

    /// Take over the instance directory of a machine a previous host kept: its overlays are
    /// already there. Binds a fresh control socket (the old file is stale) and marks the
    /// directory as this host's.
    pub(crate) fn adopt(directory: &Path, disk_extension: &'static str) -> io::Result<Self> {
        let handle = File::open(directory)?;
        let mut resources = Self {
            directory: OwnedDirectory {
                path: directory.to_owned(),
                handle: Arc::new(handle),
            },
            listener: None,
            workspace_overlay: None,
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
        populate: impl FnOnce(&mut Resources) -> Result<(), ImageError>,
    ) -> Result<Self, PreparationError> {
        let base = run_root.map_or_else(std::env::temp_dir, Path::to_owned);
        let root = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&base)
            .and_then(|()| fs::canonicalize(&base))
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
            match DirBuilder::new().mode(0o700).create(&path) {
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
        let handle = File::open(&directory).map_err(|source| PreparationError {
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
        let mut resources = Self {
            directory: OwnedDirectory {
                path: directory,
                handle: Arc::new(handle),
            },
            listener: None,
            workspace_overlay: None,
            disk_extension,
            macos: None,
            firmware_vars: None,
            top: None,
            pins: Vec::new(),
            cleaned: false,
        };
        let claimed =
            nestlet_vmm::orphans::claim(&resources.directory.path).map_err(|source| ImageError {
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
                            removal = Some((directory, None));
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
                            removal = Some((directory, Some(receiver)));
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            cleanup = Some(io::Error::other(format!(
                                "removal worker disconnected for {}",
                                directory.path.display()
                            )));
                            removal = Some((directory, Some(receiver)));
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
                    removal,
                })
            }
        }
    }

    fn prepare_files(
        &mut self,
        disks: &dyn DiskStore,
        base: &Path,
        workspace_base: Option<&Path>,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        self.bind_control_socket()?;
        disks.create_overlay(base, self.overlay_path(), timeout)?;
        if let Some(base) = workspace_base {
            let overlay = self
                .directory
                .path
                .join(format!("workspace.{}", self.disk_extension));
            disks.create_overlay(base, overlay.clone(), timeout)?;
            self.workspace_overlay = Some(overlay);
        }
        Ok(())
    }

    fn bind_control_socket(&mut self) -> Result<(), ImageError> {
        let socket = self.socket_path();
        self.listener = Some(UnixListener::bind(&socket).map_err(|source| ImageError {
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
    /// The instance's Unix control socket path.
    pub fn socket_path(&self) -> PathBuf {
        self.directory.path.join("control.sock")
    }
    /// The bound control listener, available until cleanup is attempted.
    pub fn listener(&self) -> Option<&UnixListener> {
        self.listener.as_ref()
    }
    pub(crate) fn retain_directory(&mut self) {
        self.listener.take();
        self.cleaned = true;
    }
    /// Remove owned files after the caller has stopped and reaped its child.
    /// A failed cleanup may be retried; success is idempotent.
    pub fn cleanup(&mut self) -> io::Result<()> {
        if !self.cleaned {
            self.listener.take();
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
