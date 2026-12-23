//! What Unix and Windows do differently and the shared modules need: local sockets, captured
//! output, children that end with the host, private directories and files, and file identity.
//!
//! Both versions have the same names. Modules that only make sense on Linux are not here: they
//! are left out of the other builds instead.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// Tells one file from another while both exist: device and inode, or volume and index.
pub type FileId = (u64, u64);
