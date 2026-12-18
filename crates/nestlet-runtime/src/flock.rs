//! `flock` ownership that releases promptly.

use std::fs::File;
use std::io;

use rustix::fs::{FlockOperation, flock};

/// A held `flock`, released explicitly when dropped. Closing the file is not enough: a child
/// process forked elsewhere before its `exec` shares the open file description, and the lock
/// lives until every copy is closed.
#[derive(Debug)]
pub(crate) struct Locked(File);

impl Locked {
    /// Take `operation` on `file`; the lock is held until the result is dropped.
    pub(crate) fn new(file: File, operation: FlockOperation) -> rustix::io::Result<Self> {
        flock(&file, operation)?;
        Ok(Self(file))
    }

    /// The file the lock is held on.
    pub(crate) fn file(&self) -> &File {
        &self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

/// A non-blocking exclusive lock; `Ok(None)` when another owner holds it.
pub(crate) fn try_lock(file: File) -> io::Result<Option<Locked>> {
    match Locked::new(file, FlockOperation::NonBlockingLockExclusive) {
        Ok(locked) => Ok(Some(locked)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
