use super::FileId;
use std::fs::{DirBuilder, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::Child;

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

pub fn file_id(file: &File) -> io::Result<FileId> {
    file.metadata().map(|meta| (meta.dev(), meta.ino()))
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
