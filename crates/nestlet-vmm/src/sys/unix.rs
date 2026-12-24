use super::FileId;
use std::ffi::CString;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};

pub use std::fs::{canonicalize, rename};
pub use std::os::fd::{OwnedFd, RawFd};
pub use std::os::unix::net::{UnixListener as LocalListener, UnixStream as LocalStream};

/// Bytes of a socket address path, the NUL that ends it included.
pub const SOCKET_PATH_BYTES: usize = if cfg!(target_os = "macos") { 104 } else { 108 };

/// Reads what a child writes without waiting for it.
pub type OutputReader = LocalStream;

/// A pipe for the output of a child. The reader never waits: it answers `WouldBlock`.
pub fn output_pipe() -> io::Result<(OutputReader, OwnedFd)> {
    let (reader, writer) = LocalStream::pair()?;
    reader.set_nonblocking(true)?;
    Ok((reader, writer.into()))
}

/// Two connected ends that carry one Ethernet frame per datagram. The kernel drops frames when
/// a buffer fills, so both ends get more than the few KiB of the default.
pub(crate) fn frame_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let (left, right) = std::os::unix::net::UnixDatagram::pair()?;
    let ends: (OwnedFd, OwnedFd) = (left.into(), right.into());
    for end in [&ends.0, &ends.1] {
        for (option, bytes) in [(libc::SO_SNDBUF, 1 << 20), (libc::SO_RCVBUF, 4 << 20)] {
            let bytes: libc::c_int = bytes;
            // SAFETY: the option takes an int, and the descriptor is open.
            let set = unsafe {
                libc::setsockopt(
                    end.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    (&raw const bytes).cast(),
                    size_of::<libc::c_int>() as libc::socklen_t,
                )
            };
            if set != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(ends)
}

/// Let `command` inherit `fds`, which must stay open until it is spawned.
pub(crate) fn keep_open(command: &mut Command, fds: &[RawFd]) {
    let fds = fds.to_vec();
    // SAFETY: only fcntl runs between fork and exec, and it is async-signal-safe.
    unsafe {
        command.pre_exec(move || {
            for &fd in &fds {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// Close every descriptor of the host in the child except the standard streams and `keep`.
///
/// macOS marks a pipe or a socket as private only after it exists. A child forked in between
/// would hold the pipe that tells another machine its host is alive.
#[cfg(not(target_os = "linux"))]
pub(crate) fn close_others(command: &mut Command, keep: &[RawFd]) {
    let keep = keep.to_vec();
    // SAFETY: only getdtablesize and fcntl run between fork and exec; neither allocates or locks.
    unsafe {
        command.pre_exec(move || {
            for fd in 3..libc::getdtablesize() {
                if !keep.contains(&fd) {
                    // An unused number answers EBADF.
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            Ok(())
        });
    }
}

/// Nothing to prepare: the spawner asks the kernel for each child.
pub(crate) fn end_children_with_host() -> io::Result<()> {
    Ok(())
}

/// Ask `child` to end.
pub(crate) fn terminate(child: &mut Child) -> io::Result<()> {
    // SAFETY: plain signal to a child that has not been reaped.
    if unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The number of the user this process acts as.
pub fn user_id() -> u32 {
    // SAFETY: no arguments, and it cannot fail.
    unsafe { libc::geteuid() }
}

/// Fill `bytes` from the random source of the system.
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    File::open("/dev/urandom")?.read_exact(bytes)
}

/// Create a directory that only this user can open.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

/// [`create_private_dir`] for `path` and every parent it lacks; an existing one is left as it is.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// Options that create a file only this user can open.
pub trait PrivateFile {
    fn private(&mut self) -> &mut Self;
}

impl PrivateFile for OpenOptions {
    fn private(&mut self) -> &mut Self {
        self.mode(0o600)
    }
}

/// Make a file read-only, for its owner too.
pub fn set_read_only(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(0o444))
}

/// Open a directory, to recognise it later.
pub fn open_dir(path: &Path) -> io::Result<File> {
    File::open(path)
}

pub fn file_id(file: &File) -> io::Result<FileId> {
    file.metadata().map(|meta| (meta.dev(), meta.ino()))
}

/// The identity of what `path` names, links followed.
pub fn path_id(path: &Path) -> io::Result<FileId> {
    fs::metadata(path).map(|meta| (meta.dev(), meta.ino()))
}

/// Wait until the contents of the file `path` are on disk.
pub fn sync_file(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// Wait until the names in the directory `path` are on disk.
pub fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// Bytes this user can still write to the file system of `path`.
pub fn free_space(path: &Path) -> io::Result<u64> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: plain data, filled by the call, and the path ends in NUL.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stat) != 0 {
            return Err(io::Error::last_os_error());
        }
        stat
    };
    // macOS counts in 32 bits and Linux in 64.
    #[allow(clippy::unnecessary_cast)]
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// Bytes a file takes on disk; less than its length when it has holes.
pub fn allocated(file: &File) -> io::Result<u64> {
    file.metadata().map(|meta| meta.blocks() * 512)
}

pub fn is_executable(meta: &Metadata) -> bool {
    meta.is_file() && meta.mode() & 0o111 != 0
}

pub fn read_exact_at(file: &File, bytes: &mut [u8], offset: u64) -> io::Result<()> {
    FileExt::read_exact_at(file, bytes, offset)
}
