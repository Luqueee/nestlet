use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

use super::{OciError, dir, file, io_error};
use rustix::fs::{Dir, Mode, OFlags, open};

/// Bounds host-side transfer independently from guest materialization limits.
#[derive(Clone, Copy, Debug)]
pub struct InputLimits {
    /// Maximum total bytes copied from the OCI layout.
    pub bytes: u64,
    /// Maximum number of SHA-256 blobs copied.
    pub blobs: usize,
}

impl Default for InputLimits {
    fn default() -> Self {
        Self {
            bytes: 16 * 1024 * 1024 * 1024,
            blobs: 1024,
        }
    }
}

fn copy(
    mut source: File,
    destination: &Path,
    remaining: &mut u64,
    limit: u64,
) -> Result<(), OciError> {
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|e| io_error("create staged input", e))?;
    let mut buffer = [0u8; 65536];
    loop {
        let count = source
            .read(&mut buffer)
            .map_err(|e| io_error("read OCI input", e))?;
        if count == 0 {
            return Ok(());
        }
        if count as u64 > *remaining {
            return Err(OciError::Limit {
                context: "OCI input transfer bytes".into(),
                limit,
            });
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| io_error("write staged input", e))?;
        *remaining -= count as u64;
    }
}

/// Copy a local OCI layout into a new staging directory under the transfer limits.
pub fn stage(layout: &Path, destination: &Path, limits: InputLimits) -> Result<u64, OciError> {
    let root = File::from(
        open(
            layout,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| io_error("open OCI layout", e))?,
    );
    let blobs = dir(&dir(&root, "blobs")?, "sha256")?;
    fs::create_dir(destination).map_err(|e| io_error("create input staging", e))?;
    fs::create_dir_all(destination.join("blobs/sha256"))
        .map_err(|e| io_error("create input blobs", e))?;
    let mut remaining = limits.bytes;
    for name in ["oci-layout", "index.json"] {
        copy(
            file(&root, name)?,
            &destination.join(name),
            &mut remaining,
            limits.bytes,
        )?;
    }
    // List through the already opened directory, not through its path.
    let entries = Dir::read_from(&blobs).map_err(|e| io_error("list OCI blobs", e))?;
    let mut count = 0usize;
    for entry in entries {
        let entry = entry.map_err(|e| io_error("list OCI blobs", e))?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        let name = std::str::from_utf8(name)
            .map_err(|_| io_error("blob name", io::Error::other("non-UTF-8 blob name")))?;
        if name.len() != 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(super::malformed("blob name", "expected lowercase SHA-256"));
        }
        count += 1;
        if count > limits.blobs {
            return Err(OciError::Limit {
                context: "OCI input blobs".into(),
                limit: limits.blobs as u64,
            });
        }
        copy(
            file(&blobs, name)?,
            &destination.join("blobs/sha256").join(name),
            &mut remaining,
            limits.bytes,
        )?;
    }
    Ok(limits.bytes - remaining)
}

#[cfg(test)]
#[path = "../tests/unit/oci_input.rs"]
mod tests;
