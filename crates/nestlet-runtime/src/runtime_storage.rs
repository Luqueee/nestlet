//! The files of an embedded runtime: a private directory on disk that the runtimes of one user
//! share, with a session directory for what each keeps only while it runs.

use std::{
    ffi::CString,
    fs::{self, File},
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use crate::system_disks::StagingArea;

const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;

/// File systems on which locks and shared files of several machines are not reliable.
const REMOTE: [(u32, &str); 7] = [
    (0x6969, "NFS"),
    (0x517b, "SMB"),
    (0xff53_4d42, "CIFS"),
    (0xfe53_4d42, "SMB"),
    (0x0102_1997, "9p"),
    (0x00c3_6400, "Ceph"),
    (0x5346_414f, "AFS"),
];

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

/// Access mode for a file inside a [`RuntimeStorage`].
#[derive(Clone, Copy, Debug)]
pub enum StorageFileMode {
    Read,
    Write,
    ReadWrite,
    CreateNew,
}

/// The data directory of the embedded runtimes of one user, opened by one of them.
///
/// Images, prepared disks and disk snapshots stay in it for later runs, with a database that
/// lists the snapshots. Everything else goes below
/// [`Self::session`], a directory only this runtime uses: it is removed when the storage is
/// dropped, or by the next runtime to open the data directory if the process died first.
/// Concurrent runtimes may share a data directory. It is private to the user, but no boundary
/// against other processes of that user.
///
/// Metadata of what dies with the runtime is in memory.
pub struct RuntimeStorage {
    // Removed through `directory`, so dropped before it.
    session: StagingArea,
    directory: OwnedFd,
    database: Arc<crate::state::Database>,
    kept: Arc<crate::state::Database>,
    #[cfg(test)]
    _scratch: Option<tempfile::TempDir>,
}

impl std::fmt::Debug for RuntimeStorage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeStorage")
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

fn logical_root(directory: &OwnedFd) -> PathBuf {
    PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        directory.as_raw_fd()
    ))
}

impl RuntimeStorage {
    /// Descriptor number at which an owned child receives this storage root.
    pub const CHILD_ROOT_FD: RawFd = 253;

    /// Open the data directory `path`, creating it when missing, and start a session in it.
    ///
    /// The directory must belong to this user, be closed to others and be on a local file system.
    pub fn open(path: &Path) -> io::Result<Self> {
        let failed = |error: io::Error| {
            io::Error::new(
                error.kind(),
                format!("Nestlet data directory {}: {error}", path.display()),
            )
        };
        let refused = |text: String| failed(io::Error::new(io::ErrorKind::InvalidInput, text));
        if !path.is_absolute() {
            return Err(refused("the path must be absolute".into()));
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(failed)?;
        let directory = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)
            .map_err(failed)?;
        let metadata = directory.metadata().map_err(failed)?;
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err(refused("it belongs to another user".into()));
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(refused(
                "other users can access it; run `chmod 700` on it or choose another".into(),
            ));
        }
        let directory = OwnedFd::from(directory);
        let mut info: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatfs(directory.as_raw_fd(), &mut info) } != 0 {
            return Err(failed(io::Error::last_os_error()));
        }
        let remote = REMOTE.iter().find(|(kind, _)| *kind == info.f_type as u32);
        if let Some((_, name)) = remote {
            return Err(refused(format!(
                "it is on a network file system ({name}); choose a local directory"
            )));
        }
        // Before the session: a directory of a newer SDK is left as it is.
        let kept = crate::state::Database::open(path).map_err(|error| {
            if error.kind() == io::ErrorKind::Unsupported {
                refused(format!(
                    "a newer Nestlet SDK wrote it; update this one or choose another directory with `dataDir`: {error}"
                ))
            } else {
                failed(error)
            }
        })?;
        let session = StagingArea::open(&logical_root(&directory).join("run")).map_err(failed)?;
        Ok(Self {
            session,
            directory,
            database: Arc::new(crate::state::Database::in_memory()?),
            kept: Arc::new(kept),
            #[cfg(test)]
            _scratch: None,
        })
    }

    /// A storage in a directory of its own, removed with it.
    #[cfg(test)]
    pub(crate) fn scratch() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = Self::open(&dir.path().join("sdk")).unwrap();
        storage._scratch = Some(dir);
        storage
    }

    /// The directory of what this runtime keeps only while it runs, relative to the root.
    pub fn session(&self) -> &Path {
        self.relative_path(self.session.dir())
            .expect("the session is below the root")
    }

    /// Remove the session now, once nothing of the runtime uses it any more.
    pub(crate) fn end_session(&self) -> io::Result<()> {
        self.session.remove()
    }

    /// The root as a path other code in this process can open.
    pub(crate) fn logical_root(&self) -> PathBuf {
        logical_root(&self.directory)
    }

    /// Create a process owner whose children inherit this root at `CHILD_ROOT_FD`.
    pub fn process_owner(self: &Arc<Self>) -> io::Result<Arc<nestlet_vmm::ProcessOwner>> {
        Ok(Arc::new(nestlet_vmm::ProcessOwner::with_descriptor(
            self.clone(),
            self.directory.as_raw_fd(),
            Self::CHILD_ROOT_FD,
        )?))
    }

    /// Obtain a handle to this storage's shared, private metadata.
    pub fn metadata(&self) -> RuntimeMetadata {
        RuntimeMetadata {
            database: self.database.clone(),
        }
    }

    pub(crate) fn database(&self) -> Arc<crate::state::Database> {
        self.database.clone()
    }

    /// The metadata of what stays for later runs.
    pub(crate) fn kept(&self) -> Arc<crate::state::Database> {
        self.kept.clone()
    }

    pub(crate) fn relative_path<'a>(&self, path: &'a Path) -> io::Result<&'a Path> {
        let relative = path.strip_prefix(self.logical_root()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "path is outside runtime storage",
            )
        })?;
        validate_relative(relative)?;
        Ok(relative)
    }

    pub(crate) fn logical_path(&self, relative: &Path) -> io::Result<std::path::PathBuf> {
        validate_relative(relative)?;
        Ok(self.logical_root().join(relative))
    }

    pub(crate) fn open_dir(&self, relative: &Path) -> io::Result<File> {
        validate_relative(relative)?;
        self.open_at(relative, libc::O_RDONLY | libc::O_DIRECTORY, 0)
            .map(File::from)
    }

    /// Create a nested directory tree below the root, rejecting existing non-directories.
    pub fn create_dir_all(&self, relative: &Path) -> io::Result<()> {
        validate_relative(relative)?;
        let mut current = std::path::PathBuf::new();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid directory path",
                ));
            };
            current.push(name);
            match self.create_dir(&current) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    drop(self.open_at(&current, libc::O_PATH | libc::O_DIRECTORY, 0)?);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Remove one confined subtree without following symbolic links.
    pub fn remove_tree(&self, relative: &Path) -> io::Result<()> {
        validate_relative(relative)?;
        let parent = relative
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let directory = self.open_at(parent, libc::O_PATH | libc::O_DIRECTORY, 0)?;
        remove_at(directory.as_raw_fd(), relative.file_name().unwrap())
    }

    /// Copy an immutable verified engine asset into this runtime's mutable storage.
    pub fn copy_engine_asset(
        &self,
        engine: &crate::VerifiedEngine,
        asset: &str,
        destination: &Path,
    ) -> io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::FileExt;
        let source = File::from(
            engine
                .asset(asset)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "verified engine asset is missing")
                })?
                .try_clone_to_owned()?,
        );
        let mut output = self.open_file(destination, StorageFileMode::CreateNew)?;
        let result: io::Result<()> = (|| {
            let mut offset = 0;
            let mut buffer = [0; 65536];
            loop {
                let count = source.read_at(&mut buffer, offset)?;
                if count == 0 {
                    return Ok(());
                }
                output.write_all(&buffer[..count])?;
                offset += count as u64;
            }
        })();
        if let Err(error) = result {
            drop(output);
            return match self.remove_tree(destination) {
                Ok(()) => Err(error),
                Err(cleanup) => Err(io::Error::new(
                    error.kind(),
                    format!("{error}; cleanup failed: {cleanup}"),
                )),
            };
        }
        Ok(())
    }

    pub(crate) fn link_file(&self, source: &Path, destination: &Path) -> io::Result<()> {
        validate_relative(source)?;
        validate_relative(destination)?;
        let file = self.open_file(source, StorageFileMode::Read)?;
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let directory = self.open_at(parent, libc::O_PATH | libc::O_DIRECTORY, 0)?;
        let name = CString::new(destination.file_name().unwrap().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
        let source = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
        if unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                source.as_ptr(),
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Open a regular file beneath this storage root without following symlinks.
    pub fn open_file(&self, relative: &Path, mode: StorageFileMode) -> io::Result<File> {
        validate_relative(relative)?;
        let (flags, permissions) = match mode {
            StorageFileMode::Read => (libc::O_RDONLY, 0),
            StorageFileMode::Write => (libc::O_WRONLY, 0),
            StorageFileMode::ReadWrite => (libc::O_RDWR, 0),
            StorageFileMode::CreateNew => (libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600),
        };
        let file = File::from(self.open_at(relative, flags | libc::O_NONBLOCK, permissions)?);
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "storage entry is not a regular file",
            ));
        }
        Ok(file)
    }

    /// Create one directory beneath this storage root without following symlinks.
    pub fn create_dir(&self, relative: &Path) -> io::Result<()> {
        validate_relative(relative)?;
        let name = relative.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "directory name is missing")
        })?;
        let name = CString::new(name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
        let parent = relative
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let directory = self.open_at(parent, libc::O_PATH | libc::O_DIRECTORY, 0)?;
        if unsafe { libc::mkdirat(directory.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn open_at(&self, relative: &Path, flags: i32, mode: u32) -> io::Result<OwnedFd> {
        let name = CString::new(relative.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
        let how = OpenHow {
            flags: (flags | libc::O_CLOEXEC) as u64,
            mode: mode as u64,
            resolve: RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS,
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                self.directory.as_raw_fd(),
                name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            ) as i32
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

/// A shareable handle to the in-memory metadata belonging to a storage instance.
#[derive(Clone)]
pub struct RuntimeMetadata {
    database: Arc<crate::state::Database>,
}

impl RuntimeMetadata {
    /// Record the owner of a disk in this storage instance.
    pub fn set_disk_owner(&self, id: &str, owner: u32) -> io::Result<()> {
        self.database.set_disk_owner(id, owner)
    }

    /// Read the recorded owner of a disk, if any.
    pub fn disk_owner(&self, id: &str) -> io::Result<Option<u32>> {
        self.database.disk_owner(id)
    }
}

#[cfg(target_os = "linux")]
fn remove_at(parent: RawFd, name: &std::ffi::OsStr) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let name = CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotADirectory || error.raw_os_error() == Some(libc::ELOOP)
        {
            return if unsafe { libc::unlinkat(parent, name.as_ptr(), 0) } == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            };
        }
        return Err(error);
    }
    let directory = unsafe { OwnedFd::from_raw_fd(fd) };
    for entry in rustix::fs::Dir::read_from(&directory)? {
        let entry = entry?;
        let child = entry.file_name();
        if child == c"." || child == c".." {
            continue;
        }
        remove_at(
            directory.as_raw_fd(),
            std::ffi::OsStr::from_bytes(child.to_bytes()),
        )?;
    }
    if unsafe { libc::unlinkat(parent, name.as_ptr(), libc::AT_REMOVEDIR) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn validate_relative(path: &Path) -> io::Result<()> {
    if !path
        .components()
        .any(|part| matches!(part, Component::Normal(_)))
        || path.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "storage path must be relative and contain no parent traversal",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/runtime_storage.rs"]
mod tests;
