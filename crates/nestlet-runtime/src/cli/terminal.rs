//! The terminal of the user, which a machine's process is attached to.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(super) use unix::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::*;

use crate::host_grpc::machines::wire;

/// The size of the local terminal. A guest one can also be requested without having any.
pub(super) fn size() -> wire::TerminalSize {
    let (rows, cols) = window().unwrap_or((24, 80));
    wire::TerminalSize { rows, cols }
}
