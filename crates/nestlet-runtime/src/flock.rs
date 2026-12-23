//! File lock ownership that releases promptly.

use std::fs::{File, TryLockError};
use std::io;

/// A held file lock (`flock`, or `LockFileEx` on Windows), released explicitly when dropped.
/// Closing the file is not enough: a child process forked elsewhere before its `exec` shares the
/// open file description, and the lock lives until every copy is closed.
#[derive(Debug)]
pub(crate) struct Locked(File);

impl Locked {
    /// Wait until nobody else holds a lock on `file`; it is held until the result is dropped.
    pub(crate) fn exclusive(file: File) -> io::Result<Self> {
        file.lock()?;
        Ok(Self(file))
    }

    /// Wait until nobody holds `file` exclusively, and share it with others that do this.
    pub(crate) fn shared(file: File) -> io::Result<Self> {
        file.lock_shared()?;
        Ok(Self(file))
    }

    /// The file the lock is held on.
    pub(crate) fn file(&self) -> &File {
        &self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn taken(result: Result<(), TryLockError>, file: File) -> io::Result<Option<Locked>> {
    match result {
        Ok(()) => Ok(Some(Locked(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// A non-blocking exclusive lock; `Ok(None)` when another owner holds it.
pub(crate) fn try_lock(file: File) -> io::Result<Option<Locked>> {
    taken(file.try_lock(), file)
}

/// A non-blocking shared lock; `Ok(None)` when another owner holds it exclusively.
pub(crate) fn try_lock_shared(file: File) -> io::Result<Option<Locked>> {
    taken(file.try_lock_shared(), file)
}
