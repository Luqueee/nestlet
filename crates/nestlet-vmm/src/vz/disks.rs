//! Raw copy-on-write disks, cloned with the file system's own clone call.
//!
//! `clonefile(2)` makes an independent, O(1) copy on APFS and fails where the volume
//! cannot clone. There is no fallback to copying: macOS `cp -c` silently copies in that
//! case (observed on an ExFAT volume), which is why it is not used.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ImageError;

/// Make `destination` an independent copy-on-write clone of `source`, which must not exist.
pub(super) type Cloner = fn(&Path, &Path) -> io::Result<()>;

#[cfg(target_os = "macos")]
pub(super) fn clonefile(source: &Path, destination: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, CloneFlags, fclonefileat};
    let source = fs::File::open(source)?;
    fclonefileat(&source, CWD, destination, CloneFlags::empty()).map_err(io::Error::from)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn clonefile(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "copy-on-write cloning needs macOS and an APFS volume",
    ))
}

fn failure(stage: &'static str, path: PathBuf, source: io::Error) -> ImageError {
    ImageError {
        stage,
        path,
        source,
        child: None,
        cleanup: None,
    }
}

/// Clone `source` to `destination`. A base that is missing or not a regular file fails
/// before the cloner runs; a failed clone is reported with its own error.
pub(super) fn clone(
    cloner: Cloner,
    stage: &'static str,
    source: &Path,
    destination: PathBuf,
) -> Result<(), ImageError> {
    let metadata = fs::metadata(source)
        .map_err(|error| failure("check disk to clone", source.to_owned(), error))?;
    if !metadata.is_file() {
        return Err(failure(
            "check disk to clone",
            source.to_owned(),
            io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"),
        ));
    }
    cloner(source, &destination).map_err(|error| failure(stage, destination.clone(), error))?;
    // A clone keeps the base's permissions, and the base may be a read-only cache entry:
    // the clone is this instance's own disk and must be writable.
    use std::os::unix::fs::PermissionsExt;
    if let Err(error) = fs::set_permissions(&destination, fs::Permissions::from_mode(0o600)) {
        let mut failure = failure("make clone writable", destination.clone(), error);
        failure.cleanup = fs::remove_file(&destination).err();
        return Err(failure);
    }
    Ok(())
}

pub(super) fn create_overlay(
    cloner: Cloner,
    base: &Path,
    overlay: PathBuf,
    _timeout: Duration,
) -> Result<(), ImageError> {
    clone(cloner, "create overlay", base, overlay)
}

pub(super) fn convert_overlay(
    cloner: Cloner,
    overlay: &Path,
    output: PathBuf,
    _timeout: Duration,
) -> Result<(), ImageError> {
    clone(cloner, "convert workspace disk", overlay, output)
}
