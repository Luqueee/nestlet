//! macOS image bundle: a directory with `manifest.json` and the files it names.
//!
//! `Bundle::open` is cheap (paths and sizes) and runs on every launch. `verify_hashes` reads
//! every file in full (about 35 s for a 64 GiB raw base plus a 6 GiB state on the lab host), so
//! callers run it when a bundle is installed or on request, not per launch.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MANIFEST: &str = "manifest.json";
const MANIFEST_LIMIT: u64 = 1 << 20;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    /// Output of the QEMU build the memory state and disks were prepared with.
    pub qemu_version: String,
    pub machine: String,
    pub cpu_model: String,
    /// SMC `osk` device property macOS checks at boot; kept in the bundle, not in this repository.
    pub smc_osk: String,
    pub memory_mib: u32,
    pub vcpus: u32,
    /// Raw base disk, never written by a workspace.
    pub base_disk: FileEntry,
    /// qcow2 layer over `base_disk` (relative backing path) holding the disk writes made before
    /// the memory state was saved; workspaces layer over it. Required with `memory_state`.
    pub golden_overlay: Option<FileEntry>,
    pub loader_disk: FileEntry,
    pub firmware_code: FileEntry,
    pub firmware_vars: FileEntry,
    /// Present only when the bundle can be restored instead of cold booted.
    pub memory_state: Option<FileEntry>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    /// Relative path inside the bundle directory.
    pub path: String,
    pub size: u64,
    /// Lowercase hex SHA-256 of the whole file.
    pub sha256: String,
}

#[derive(Debug)]
pub enum BundleError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Manifest(String),
    UnsafePath {
        name: &'static str,
        path: String,
    },
    Missing {
        name: &'static str,
        path: PathBuf,
    },
    SizeMismatch {
        name: &'static str,
        expected: u64,
        actual: u64,
    },
    HashMismatch {
        name: &'static str,
        path: PathBuf,
    },
    QemuVersion {
        expected: String,
        installed: String,
    },
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "read {}: {source}", path.display()),
            Self::Manifest(reason) => write!(f, "invalid bundle manifest: {reason}"),
            Self::UnsafePath { name, path } => {
                write!(f, "bundle file {name} has an unsafe path {path:?}")
            }
            Self::Missing { name, path } => {
                write!(
                    f,
                    "bundle file {name} is missing or not a regular file: {}",
                    path.display()
                )
            }
            Self::SizeMismatch {
                name,
                expected,
                actual,
            } => {
                write!(
                    f,
                    "bundle file {name} has {actual} bytes, the manifest says {expected}"
                )
            }
            Self::HashMismatch { name, path } => {
                write!(
                    f,
                    "bundle file {name} does not match its manifest hash: {}",
                    path.display()
                )
            }
            Self::QemuVersion {
                expected,
                installed,
            } => write!(
                f,
                "bundle was prepared with QEMU {expected:?} but {installed:?} is installed"
            ),
        }
    }
}

impl std::error::Error for BundleError {}

#[derive(Debug)]
pub struct Bundle {
    dir: PathBuf,
    manifest: Manifest,
}

impl Bundle {
    /// Parse the manifest and check that every named file is a regular file of the stated size.
    pub fn open(dir: &Path) -> Result<Self, BundleError> {
        let manifest_path = dir.join(MANIFEST);
        let io = |path: &Path| {
            let path = path.to_owned();
            move |source| BundleError::Io { path, source }
        };
        let file = File::open(&manifest_path).map_err(io(&manifest_path))?;
        let mut text = String::new();
        file.take(MANIFEST_LIMIT + 1)
            .read_to_string(&mut text)
            .map_err(io(&manifest_path))?;
        if text.len() as u64 > MANIFEST_LIMIT {
            return Err(BundleError::Manifest(
                "manifest is larger than 1 MiB".into(),
            ));
        }
        let manifest: Manifest = serde_json::from_str(&text)
            .map_err(|error| BundleError::Manifest(error.to_string()))?;
        if manifest.version != 1 {
            return Err(BundleError::Manifest(format!(
                "unsupported version {}",
                manifest.version
            )));
        }
        if manifest.smc_osk.is_empty()
            || manifest.machine.is_empty()
            || manifest.cpu_model.is_empty()
        {
            return Err(BundleError::Manifest(
                "machine, cpu_model and smc_osk must not be empty".into(),
            ));
        }
        if manifest.memory_mib == 0 || manifest.vcpus == 0 {
            return Err(BundleError::Manifest(
                "memory and vCPU count must be nonzero".into(),
            ));
        }
        if manifest.memory_state.is_some() && manifest.golden_overlay.is_none() {
            return Err(BundleError::Manifest(
                "a memory state needs the golden overlay it was saved with".into(),
            ));
        }
        let bundle = Self {
            dir: dir.to_owned(),
            manifest,
        };
        let mut seen = HashSet::new();
        for (name, entry) in bundle.entries() {
            let digest_ok = entry.sha256.len() == 64
                && entry
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !digest_ok {
                return Err(BundleError::Manifest(format!(
                    "{name} has a malformed sha256"
                )));
            }
            let relative = Path::new(&entry.path);
            let safe = !entry.path.is_empty()
                && relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)));
            if !safe || entry.path == MANIFEST {
                return Err(BundleError::UnsafePath {
                    name,
                    path: entry.path.clone(),
                });
            }
            if !seen.insert(entry.path.as_str()) {
                return Err(BundleError::Manifest(format!(
                    "{name} reuses path {:?}",
                    entry.path
                )));
            }
            let path = dir.join(relative);
            // symlink_metadata: a link could point outside the bundle.
            let meta = fs::symlink_metadata(&path)
                .ok()
                .filter(|meta| meta.file_type().is_file())
                .ok_or(BundleError::Missing {
                    name,
                    path: path.clone(),
                })?;
            if meta.len() != entry.size {
                return Err(BundleError::SizeMismatch {
                    name,
                    expected: entry.size,
                    actual: meta.len(),
                });
            }
        }
        Ok(bundle)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn path(&self, entry: &FileEntry) -> PathBuf {
        self.dir.join(&entry.path)
    }

    /// Read every file in full and compare it with the manifest.
    pub fn verify_hashes(&self) -> Result<(), BundleError> {
        let mut buffer = vec![0; 1 << 20];
        for (name, entry) in self.entries() {
            let path = self.path(entry);
            let io = |source| BundleError::Io {
                path: path.clone(),
                source,
            };
            let mut file = File::open(&path).map_err(io)?;
            let mut hasher = Sha256::new();
            loop {
                let read = file.read(&mut buffer).map_err(io)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            let digest: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if digest != entry.sha256 {
                return Err(BundleError::HashMismatch { name, path });
            }
        }
        Ok(())
    }

    /// A memory state is only valid with the QEMU build it was saved with.
    pub fn check_qemu_version(&self, installed: &str) -> Result<(), BundleError> {
        if self.manifest.qemu_version == installed {
            return Ok(());
        }
        Err(BundleError::QemuVersion {
            expected: self.manifest.qemu_version.clone(),
            installed: installed.to_owned(),
        })
    }

    fn entries(&self) -> impl Iterator<Item = (&'static str, &FileEntry)> {
        let m = &self.manifest;
        [
            ("base_disk", Some(&m.base_disk)),
            ("golden_overlay", m.golden_overlay.as_ref()),
            ("loader_disk", Some(&m.loader_disk)),
            ("firmware_code", Some(&m.firmware_code)),
            ("firmware_vars", Some(&m.firmware_vars)),
            ("memory_state", m.memory_state.as_ref()),
        ]
        .into_iter()
        .filter_map(|(name, entry)| entry.map(|entry| (name, entry)))
    }
}

#[cfg(test)]
#[path = "../tests/unit/macos_bundle.rs"]
mod tests;
