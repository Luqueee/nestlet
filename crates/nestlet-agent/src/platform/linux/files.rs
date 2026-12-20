//! Regular-file reads and writes confined beneath a root directory.
//!
//! Every path is resolved with `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)` from a
//! directory descriptor of the root, so an absolute link, a `..` or a magic link that leaves it
//! fails instead of touching what it points at.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};

use nestlet_protocol::v3::ProcessRoot;

use super::workspace;

const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_BENEATH: u64 = 0x08;
const CHUNK: usize = 64 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_owned())
}

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the path leaves the root or goes through a link",
    )
}

/// Turns the kernel's refusals to leave the root into one error.
fn confined(error: io::Error) -> io::Error {
    match error.raw_os_error() {
        Some(libc::EXDEV | libc::ELOOP) => denied(),
        _ => error,
    }
}

pub(super) fn root_fd(root: ProcessRoot) -> io::Result<OwnedFd> {
    let path = match root {
        ProcessRoot::Guest => CString::new("/").unwrap(),
        ProcessRoot::Workspace => workspace::mounted_root()?,
        ProcessRoot::Unspecified => return Err(invalid("a root is required")),
    };
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(super) fn open_at(dir: &OwnedFd, path: &CStr, flags: i32, mode: u32) -> io::Result<OwnedFd> {
    let how = OpenHow {
        flags: (flags | libc::O_CLOEXEC) as u64,
        mode: u64::from(mode),
        resolve: RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir.as_raw_fd(),
            path.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    } as i32;
    if fd < 0 {
        return Err(confined(io::Error::last_os_error()));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The directory part (relative to the root) and the file name of an absolute path.
fn split(path: &str) -> io::Result<(CString, CString)> {
    if !path.starts_with('/') || path.as_bytes().contains(&0) {
        return Err(invalid("the path must be absolute and free of NUL"));
    }
    let (dir, name) = path[1..].rsplit_once('/').unwrap_or((".", &path[1..]));
    if name.is_empty() || name == "." || name == ".." {
        return Err(invalid("the path must name a file"));
    }
    let dir = if dir.is_empty() { "." } else { dir };
    Ok((CString::new(dir).unwrap(), CString::new(name).unwrap()))
}

/// Streams a regular file of at most `max` bytes to `send`, which returns false once nobody
/// listens any more.
pub(crate) fn read(
    root: ProcessRoot,
    path: &str,
    max: u64,
    send: impl FnMut(Vec<u8>) -> bool,
) -> io::Result<()> {
    read_in(&root_fd(root)?, path, max, send)
}

fn read_in(
    root: &OwnedFd,
    path: &str,
    max: u64,
    mut send: impl FnMut(Vec<u8>) -> bool,
) -> io::Result<()> {
    split(path)?;
    let relative = CString::new(&path[1..]).unwrap();
    let fd = open_at(
        root,
        &relative,
        libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOCTTY,
        0,
    )?;
    let mut file = File::from(fd);
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid("not a regular file"));
    }
    let too_large = || {
        io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("the file exceeds {max} bytes"),
        )
    };
    if metadata.len() > max {
        return Err(too_large());
    }
    let mut total = 0u64;
    let mut buffer = vec![0u8; CHUNK];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        total += read as u64;
        // The file may have grown since it was measured.
        if total > max {
            return Err(too_large());
        }
        if !send(buffer[..read].to_vec()) {
            return Ok(());
        }
    }
}

/// A file being written beside its destination; dropped before `commit`, it leaves nothing.
pub(crate) struct Writer {
    dir: OwnedFd,
    name: CString,
    temp: CString,
    file: File,
    mode: u32,
    max: u64,
    written: u64,
    committed: bool,
}

impl Writer {
    pub(crate) fn create(root: ProcessRoot, path: &str, mode: u32, max: u64) -> io::Result<Self> {
        Self::create_in(&root_fd(root)?, path, mode, max)
    }

    fn create_in(root: &OwnedFd, path: &str, mode: u32, max: u64) -> io::Result<Self> {
        if mode & !0o7777 != 0 {
            return Err(invalid("invalid file mode"));
        }
        if max == 0 {
            return Err(invalid("max_bytes is required"));
        }
        let (dir, name) = split(path)?;
        let dir = open_at(root, &dir, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let mut existing = std::mem::MaybeUninit::<libc::stat>::uninit();
        let found = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                existing.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0;
        if found && unsafe { existing.assume_init() }.st_mode & libc::S_IFMT == libc::S_IFLNK {
            return Err(denied());
        }
        let temp = CString::new(format!(
            ".nestlet-write-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
        .unwrap();
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                temp.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            dir,
            name,
            temp,
            file: unsafe { File::from_raw_fd(fd) },
            mode: if mode == 0 { 0o644 } else { mode },
            max,
            written: 0,
            committed: false,
        })
    }

    pub(crate) fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.written += data.len() as u64;
        if self.written > self.max {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                format!("the file exceeds {} bytes", self.max),
            ));
        }
        self.file.write_all(data)
    }

    /// Makes the file visible at its path and returns its size.
    pub(crate) fn commit(mut self) -> io::Result<u64> {
        self.file.sync_all()?;
        if unsafe { libc::fchmod(self.file.as_raw_fd(), self.mode) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let dir = self.dir.as_raw_fd();
        if unsafe { libc::renameat(dir, self.temp.as_ptr(), dir, self.name.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        self.committed = true;
        Ok(self.written)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if !self.committed {
            unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.temp.as_ptr(), 0) };
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/files.rs"]
mod tests;
