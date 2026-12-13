//! Raw copy-on-write disks, cloned by an external tool.
//!
//! The tool is run as `<tool> -c -- <source> <destination>`; on macOS `cp -c`
//! clones with `clonefile(2)`. There is no full-copy fallback in this code.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::ImageError;
use crate::tool::{self, Tool, failure};

pub(super) fn clone_command(tool: &Path, source: &Path, destination: &Path) -> Command {
    let mut command = Command::new(tool);
    command.args(["-c", "--"]).arg(source).arg(destination);
    command
}

/// Clone `source` to `destination`. A failed clone leaves no destination file
/// unless the tool could not be confirmed stopped, in which case the error
/// carries the child and the file is left for the caller's cleanup.
fn clone(
    clone_tool: &Path,
    source: &Path,
    destination: PathBuf,
    timeout: Duration,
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
    let result = tool::run(
        Tool::Cp,
        clone_command(clone_tool, source, &destination),
        clone_tool,
        "run cp",
        destination.clone(),
        timeout,
    );
    if let Err(mut error) = result {
        if error.child.is_none() {
            match fs::remove_file(&destination) {
                Ok(()) => {}
                Err(removal) if removal.kind() == io::ErrorKind::NotFound => {}
                Err(removal) => error.cleanup = Some(removal),
            }
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn create_overlay(
    clone_tool: &Path,
    base: &Path,
    overlay: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    clone(clone_tool, base, overlay, timeout)
}

pub(super) fn convert_overlay(
    clone_tool: &Path,
    overlay: &Path,
    output: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    clone(clone_tool, overlay, output, timeout).map_err(|error| ImageError {
        stage: "convert workspace disk",
        ..error
    })
}
