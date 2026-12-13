//! Stand-in for fs-verity on hosts that lack it: nothing is sealed, so cache
//! records are whole-disk hashes.

use std::{fs::File, io};

pub(super) fn enable(_: &File) -> io::Result<bool> {
    Ok(false)
}

pub(super) fn measure(_: &File) -> io::Result<Option<[u8; 32]>> {
    Ok(None)
}
