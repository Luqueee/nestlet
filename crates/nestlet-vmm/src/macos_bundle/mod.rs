//! A sealed macOS bundle: the installed disk, auxiliary storage and hardware model a
//! macOS guest boots from, with a manifest of SHA-256 digests.
//!
//! [`verify`] only reads. It rejects a missing, unlisted or modified file, an unsupported
//! manifest version and anything that is not a regular file, and names the file.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const MANIFEST_FILE: &str = "manifest.json";
pub const DISK_FILE: &str = "disk.img";
pub const AUXILIARY_STORAGE_FILE: &str = "auxiliary.bin";
pub const HARDWARE_MODEL_FILE: &str = "hardware-model.bin";

const REQUIRED: [&str; 3] = [DISK_FILE, AUXILIARY_STORAGE_FILE, HARDWARE_MODEL_FILE];
const VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// The framework refuses raw disks whose size is not a multiple of this.
const DISK_BLOCK: u64 = 512;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    /// File name to lowercase hexadecimal SHA-256.
    files: BTreeMap<String, String>,
    /// Informative: the guest macOS build and the agent installed in the disk.
    #[serde(default)]
    guest_build: Option<String>,
    #[serde(default)]
    agent_sha256: Option<String>,
}

/// A bundle whose files matched its manifest when [`verify`] ran.
#[derive(Clone, Debug)]
pub struct Bundle {
    directory: PathBuf,
    digest: String,
    guest_build: Option<String>,
    agent_sha256: Option<String>,
}

impl Bundle {
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn disk(&self) -> PathBuf {
        self.directory.join(DISK_FILE)
    }
    pub fn auxiliary_storage(&self) -> PathBuf {
        self.directory.join(AUXILIARY_STORAGE_FILE)
    }
    pub fn hardware_model(&self) -> PathBuf {
        self.directory.join(HARDWARE_MODEL_FILE)
    }
    /// SHA-256 of the manifest bytes: names the bundle in evidence.
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn guest_build(&self) -> Option<&str> {
        self.guest_build.as_deref()
    }
    pub fn agent_sha256(&self) -> Option<&str> {
        self.agent_sha256.as_deref()
    }
}

fn invalid(directory: &Path, message: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("macOS bundle {}: {message}", directory.display()),
    )
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        write!(out, "{byte:02x}").unwrap();
        out
    })
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Open a regular file without following a final symbolic link.
fn open_regular(directory: &Path, name: &str) -> io::Result<(File, u64)> {
    let path = directory.join(name);
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "macOS bundle {}: listed file {name} is missing",
                    directory.display()
                ),
            )
        } else {
            error
        }
    })?;
    if !metadata.is_file() {
        return Err(invalid(
            directory,
            format_args!("{name} is not a regular file"),
        ));
    }
    Ok((File::open(&path)?, metadata.len()))
}

fn sha256(mut file: File) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hex(&hasher.finalize()));
        }
        hasher.update(&buffer[..read]);
    }
}

/// Check the manifest and every digest of the bundle in `directory`.
pub fn verify(directory: &Path) -> io::Result<Bundle> {
    if !fs::metadata(directory)?.is_dir() {
        return Err(invalid(directory, "not a directory"));
    }
    let (manifest_file, manifest_len) = open_regular(directory, MANIFEST_FILE)?;
    if manifest_len > MAX_MANIFEST_BYTES {
        return Err(invalid(
            directory,
            format_args!("{MANIFEST_FILE} exceeds 64 KiB"),
        ));
    }
    let mut bytes = Vec::new();
    manifest_file
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|error| invalid(directory, format_args!("{MANIFEST_FILE}: {error}")))?;
    if manifest.version != VERSION {
        return Err(invalid(
            directory,
            format_args!(
                "unsupported manifest version {} (supported: {VERSION})",
                manifest.version
            ),
        ));
    }
    for name in manifest.files.keys() {
        if !REQUIRED.contains(&name.as_str()) {
            return Err(invalid(
                directory,
                format_args!("manifest lists unknown file {name}"),
            ));
        }
    }
    for name in REQUIRED {
        match manifest.files.get(name) {
            None => {
                return Err(invalid(
                    directory,
                    format_args!("manifest does not list {name}"),
                ));
            }
            Some(digest) if !is_digest(digest) => {
                return Err(invalid(
                    directory,
                    format_args!("manifest digest of {name} is not 64 lowercase hex digits"),
                ));
            }
            Some(_) => {}
        }
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != MANIFEST_FILE && !REQUIRED.iter().any(|required| name == *required) {
            return Err(invalid(
                directory,
                format_args!("unlisted file {}", name.to_string_lossy()),
            ));
        }
    }
    for name in REQUIRED {
        let (file, length) = open_regular(directory, name)?;
        if name == DISK_FILE && length % DISK_BLOCK != 0 {
            return Err(invalid(
                directory,
                format_args!("{name} size {length} is not a multiple of {DISK_BLOCK} bytes"),
            ));
        }
        if sha256(file)? != manifest.files[name] {
            return Err(invalid(
                directory,
                format_args!("{name} does not match its manifest digest"),
            ));
        }
    }
    Ok(Bundle {
        directory: directory.to_owned(),
        digest: hex(&Sha256::digest(&bytes)),
        guest_build: manifest.guest_build,
        agent_sha256: manifest.agent_sha256,
    })
}

#[cfg(test)]
mod tests;
