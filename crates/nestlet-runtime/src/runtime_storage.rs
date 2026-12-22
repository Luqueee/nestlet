//! A bounded tmpfs reachable only through a retained directory descriptor.

use std::{
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::ffi::OsStrExt,
    },
    path::{Component, Path},
    sync::Arc,
    time::Duration,
};

const WALL: libc::c_int = 0x40000000;
const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;

#[repr(C)]
#[derive(Default)]
struct CloneArgs {
    flags: u64,
    pidfd: u64,
    child_tid: u64,
    parent_tid: u64,
    exit_signal: u64,
    stack: u64,
    stack_size: u64,
    tls: u64,
    set_tid: u64,
    set_tid_size: u64,
    cgroup: u64,
}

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

/// Bounded, anonymous runtime files and a private in-memory metadata database.
///
/// Linux user namespaces and thread pidfds (Linux 6.9 or later) are required. The
/// mount is released when this value and all files opened from it are dropped.
/// Metadata remains in memory until its last handle is dropped. The filesystem
/// is not a security boundary against other processes of the same UID.
/// Like other tmpfs pages, data can be swapped or included in a core dump.
///
/// `bytes` limits file data and, independently, the logical SQLite database
/// size. SQLite's transient query allocations are not included in that limit.
pub struct RuntimeStorage {
    directory: OwnedFd,
    database: Arc<crate::state::Database>,
}

impl std::fmt::Debug for RuntimeStorage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeStorage")
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

impl RuntimeStorage {
    /// Descriptor number at which an owned child receives this storage root.
    pub const CHILD_ROOT_FD: RawFd = 253;

    pub fn new(bytes: u64) -> io::Result<Self> {
        if bytes == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "tmpfs size must be nonzero",
            ));
        }
        let database = Arc::new(crate::state::Database::in_memory()?);
        database.read(|conn| {
            let page_size: i64 = conn
                .query_row("PRAGMA page_size", [], |row| row.get(0))
                .map_err(crate::state::sql)?;
            let pages: i64 = conn
                .query_row("PRAGMA page_count", [], |row| row.get(0))
                .map_err(crate::state::sql)?;
            let page_size = u64::try_from(page_size)
                .ok()
                .filter(|size| *size > 0)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid SQLite page size")
                })?;
            let pages = u64::try_from(pages).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid SQLite page count")
            })?;
            let maximum = bytes / page_size;
            if maximum > 0xffff_fffe {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "storage limit exceeds SQLite's maximum page count",
                ));
            }
            if maximum < pages {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "storage limit is too small for the metadata schema",
                ));
            }
            let maximum = i64::try_from(maximum).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "SQLite page limit is out of range",
                )
            })?;
            conn.pragma_update(None, "max_page_count", maximum)
                .map_err(crate::state::sql)
        })?;
        let options = CString::new(format!("size={bytes},mode=700")).unwrap();
        let uid_map = CString::new(format!("0 {} 1\n", unsafe { libc::geteuid() })).unwrap();
        let gid_map = CString::new(format!("0 {} 1\n", unsafe { libc::getegid() })).unwrap();
        let parent = unsafe { libc::syscall(libc::SYS_gettid) as libc::pid_t };
        let parent_fd = unsafe { libc::syscall(libc::SYS_pidfd_open, parent, libc::O_EXCL) as i32 };
        if parent_fd < 0 {
            return Err(io::Error::other(format!(
                "volatile storage needs thread pidfd support (Linux 6.9+): {}",
                io::Error::last_os_error()
            )));
        }
        let parent_fd = unsafe { OwnedFd::from_raw_fd(parent_fd) };
        let mut sockets = [-1; 2];
        if unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                0,
                sockets.as_mut_ptr(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        let receiver = unsafe { OwnedFd::from_raw_fd(sockets[0]) };
        let sender = unsafe { OwnedFd::from_raw_fd(sockets[1]) };
        let mut child_fd = -1i32;
        let args = CloneArgs {
            flags: libc::CLONE_PIDFD as u64,
            pidfd: (&mut child_fd as *mut i32) as u64,
            ..CloneArgs::default()
        };
        let pid =
            unsafe { libc::syscall(libc::SYS_clone3, &args, std::mem::size_of::<CloneArgs>()) };
        if pid < 0 {
            return Err(io::Error::other(format!(
                "volatile storage needs clone3 and pidfd: {}",
                io::Error::last_os_error()
            )));
        }
        if pid == 0 {
            unsafe {
                libc::close(receiver.as_raw_fd());
                create_mount(
                    sender.as_raw_fd(),
                    parent_fd.as_raw_fd(),
                    uid_map.as_ptr(),
                    gid_map.as_ptr(),
                    options.as_ptr(),
                );
            }
        }
        let child_fd = unsafe { OwnedFd::from_raw_fd(child_fd) };
        drop(sender);
        let result = receive_mount(receiver.as_raw_fd(), child_fd.as_raw_fd());
        if result.is_err() {
            unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    child_fd.as_raw_fd(),
                    libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                );
            }
        }
        let status = wait_child(child_fd, Duration::from_secs(10));
        let directory = match (result, status) {
            (Ok(directory), Ok(())) => directory,
            (Err(error), Ok(())) | (Ok(_), Err(error)) => return Err(error),
            (Err(setup), Err(cleanup)) => {
                return Err(io::Error::new(
                    setup.kind(),
                    format!("{setup}; helper cleanup: {cleanup}"),
                ));
            }
        };
        let file = File::from(directory.try_clone()?);
        if !file.metadata()?.is_dir() {
            return Err(io::Error::other(
                "volatile mount did not return a directory",
            ));
        }
        let mut info: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatfs(directory.as_raw_fd(), &mut info) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if info.f_type as u64 != 0x0102_1994 {
            return Err(io::Error::other("volatile mount is not tmpfs"));
        }
        Ok(Self {
            directory,
            database,
        })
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

    pub(crate) fn relative_path<'a>(&self, path: &'a Path) -> io::Result<&'a Path> {
        let root = std::path::PathBuf::from(format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            self.directory.as_raw_fd()
        ));
        let relative = path.strip_prefix(root).map_err(|_| {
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
        Ok(std::path::PathBuf::from(format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            self.directory.as_raw_fd()
        ))
        .join(relative))
    }

    pub(crate) fn open_dir(&self, relative: &Path) -> io::Result<File> {
        validate_relative(relative)?;
        self.open(relative, libc::O_RDONLY | libc::O_DIRECTORY, 0)
            .map(File::from)
    }

    /// Create a nested directory tree below the mount, rejecting existing non-directories.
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
                    drop(self.open(&current, libc::O_PATH | libc::O_DIRECTORY, 0)?);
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
        let directory = self.open(parent, libc::O_PATH | libc::O_DIRECTORY, 0)?;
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
        let directory = self.open(parent, libc::O_PATH | libc::O_DIRECTORY, 0)?;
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
        let file = File::from(self.open(relative, flags | libc::O_NONBLOCK, permissions)?);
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
        let directory = self.open(parent, libc::O_PATH | libc::O_DIRECTORY, 0)?;
        if unsafe { libc::mkdirat(directory.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn open(&self, relative: &Path, flags: i32, mode: u32) -> io::Result<OwnedFd> {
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

unsafe fn fail(socket: RawFd) -> ! {
    let error = unsafe { *libc::__errno_location() };
    unsafe {
        libc::send(
            socket,
            (&error as *const i32).cast(),
            std::mem::size_of::<i32>(),
            libc::MSG_NOSIGNAL,
        );
        libc::_exit(1);
    }
}

unsafe fn parent_alive(parent: RawFd) -> bool {
    let mut watch = libc::pollfd {
        fd: parent,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let n = unsafe { libc::poll(&mut watch, 1, 0) };
        if n >= 0 {
            return n == 0;
        }
        if unsafe { *libc::__errno_location() } != libc::EINTR {
            return false;
        }
    }
}

unsafe fn write_mapping(path: &std::ffi::CStr, value: *const libc::c_char, length: usize) -> bool {
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return false;
    }
    let written = loop {
        let written = unsafe { libc::write(fd, value.cast(), length) };
        if written >= 0 || unsafe { *libc::__errno_location() } != libc::EINTR {
            break written;
        }
    };
    let error = if written < 0 {
        unsafe { *libc::__errno_location() }
    } else {
        libc::EIO
    };
    unsafe {
        libc::close(fd);
        *libc::__errno_location() = error;
    }
    written == length as isize
}

#[repr(align(8))]
struct Control([u8; 64]);

unsafe fn create_mount(
    socket: RawFd,
    parent: RawFd,
    uid_map: *const libc::c_char,
    gid_map: *const libc::c_char,
    options: *const libc::c_char,
) -> ! {
    unsafe {
        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
            fail(socket);
        }
        if !parent_alive(parent) {
            *libc::__errno_location() = libc::ECHILD;
            fail(socket);
        }
        if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 {
            fail(socket);
        }
        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
            fail(socket);
        }
        if !parent_alive(parent) {
            *libc::__errno_location() = libc::ECHILD;
            fail(socket);
        }
        if libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) != 0
            || !write_mapping(c"/proc/self/uid_map", uid_map, libc::strlen(uid_map))
            || !write_mapping(c"/proc/self/setgroups", c"deny\n".as_ptr(), 5)
            || !write_mapping(c"/proc/self/gid_map", gid_map, libc::strlen(gid_map))
            || libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) != 0
        {
            fail(socket);
        }
        if libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) != 0 {
            *libc::__errno_location() = libc::EPERM;
            fail(socket);
        }
        if !parent_alive(parent) {
            *libc::__errno_location() = libc::ECHILD;
            fail(socket);
        }
        if libc::mount(
            std::ptr::null(),
            c"/".as_ptr(),
            std::ptr::null(),
            libc::MS_PRIVATE | libc::MS_REC,
            std::ptr::null(),
        ) != 0
        {
            fail(socket);
        }
        if libc::mount(
            c"tmpfs".as_ptr(),
            c"/dev/shm".as_ptr(),
            c"tmpfs".as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV,
            options.cast(),
        ) != 0
        {
            fail(socket);
        }
        let fd = libc::open(
            c"/dev/shm".as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        );
        if fd < 0 {
            fail(socket);
        }
        let mut code = 0i32;
        let mut iov = libc::iovec {
            iov_base: (&mut code as *mut i32).cast(),
            iov_len: std::mem::size_of::<i32>(),
        };
        let mut control = Control([0; 64]);
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.0.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(std::mem::size_of::<i32>() as u32) as _;
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<i32>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<i32>(), fd);
        if libc::sendmsg(socket, &message, libc::MSG_NOSIGNAL)
            != std::mem::size_of::<i32>() as isize
        {
            fail(socket);
        }
        libc::_exit(0);
    }
}

fn receive_mount(socket: RawFd, child: RawFd) -> io::Result<OwnedFd> {
    let mut watch = [
        libc::pollfd {
            fd: socket,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: child,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline
            .checked_duration_since(std::time::Instant::now())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::TimedOut, "volatile mount helper timed out")
            })?;
        let rc = unsafe {
            libc::poll(
                watch.as_mut_ptr(),
                2,
                (left.as_millis() + 1).min(i32::MAX as u128) as i32,
            )
        };
        if rc < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if rc == 0 {
            continue;
        }
        if watch[0].revents != 0 {
            break;
        }
        if watch[1].revents != 0 {
            return Err(io::Error::other(
                "volatile mount helper exited before returning its mount",
            ));
        }
    }
    let mut code = 0i32;
    let mut iov = libc::iovec {
        iov_base: (&mut code as *mut i32).cast(),
        iov_len: std::mem::size_of::<i32>(),
    };
    let mut control = Control([0; 64]);
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.0.as_mut_ptr().cast();
    message.msg_controllen = control.0.len() as _;
    let n = loop {
        let n = unsafe { libc::recvmsg(socket, &mut message, libc::MSG_CMSG_CLOEXEC) };
        if n >= 0 {
            break n;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    if n != std::mem::size_of::<i32>() as isize || message.msg_flags & libc::MSG_CTRUNC != 0 {
        return Err(io::Error::other(
            "volatile mount helper returned an invalid response",
        ));
    }
    if code != 0 {
        return Err(io::Error::new(
            io::Error::from_raw_os_error(code).kind(),
            format!(
                "volatile tmpfs setup failed: {}",
                io::Error::from_raw_os_error(code)
            ),
        ));
    }
    let header = unsafe { libc::CMSG_FIRSTHDR(&message) };
    if header.is_null()
        || unsafe {
            (*header).cmsg_level != libc::SOL_SOCKET
                || (*header).cmsg_type != libc::SCM_RIGHTS
                || (*header).cmsg_len as u64
                    != libc::CMSG_LEN(std::mem::size_of::<i32>() as u32) as u64
        }
    {
        return Err(io::Error::other(
            "volatile mount helper did not return a descriptor",
        ));
    }
    let fd = unsafe { std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<i32>()) };
    if fd < 0 {
        return Err(io::Error::other(
            "volatile mount helper returned an invalid descriptor",
        ));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn wait_child(child: OwnedFd, timeout: Duration) -> io::Result<()> {
    wait_child_with(child, timeout, |child| {
        std::thread::Builder::new()
            .name("nestlet-storage-reaper".to_owned())
            .spawn(move || {
                let _ = reap_child(child.as_raw_fd(), 0);
            })
            .map(|_| ())
    })
}

fn wait_child_with(
    child: OwnedFd,
    timeout: Duration,
    start_reaper: impl FnOnce(OwnedFd) -> io::Result<()>,
) -> io::Result<()> {
    let deadline = std::time::Instant::now() + timeout;
    let mut watch = libc::pollfd {
        fd: child.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let error = loop {
        let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break io::Error::new(
                io::ErrorKind::TimedOut,
                "volatile mount helper did not exit",
            );
        };
        let rc = unsafe {
            libc::poll(
                &mut watch,
                1,
                (left.as_millis() + 1).min(i32::MAX as u128) as i32,
            )
        };
        if rc > 0 && watch.revents & libc::POLLIN != 0 {
            let info = reap_child(child.as_raw_fd(), libc::WNOHANG)?;
            if unsafe { info.si_pid() } == 0 {
                break io::Error::other("volatile mount helper became ready without exiting");
            }
            if info.si_code != libc::CLD_EXITED || unsafe { info.si_status() } != 0 {
                return Err(io::Error::other(
                    "volatile mount helper did not exit successfully",
                ));
            }
            return Ok(());
        }
        if rc > 0 {
            break io::Error::other("volatile mount helper pidfd reported an error");
        }
        if rc < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                break error;
            }
        }
    };

    unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            child.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        );
    }
    start_reaper(child).map_err(|spawn| {
        io::Error::other(format!(
            "{error}; cannot start helper reaper ({spawn}); helper cleanup is unconfirmed and it may become a zombie"
        ))
    })?;
    Err(error)
}

fn reap_child(child: RawFd, options: libc::c_int) -> io::Result<libc::siginfo_t> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        if unsafe {
            libc::waitid(
                libc::P_PIDFD,
                child as libc::id_t,
                &mut info,
                libc::WEXITED | WALL | options,
            )
        } == 0
        {
            return Ok(info);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/runtime_storage.rs"]
mod tests;
