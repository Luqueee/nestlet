//! A local store of immutable system disk generations and paired stage manifests.
//!
//! Layout under the store root: `disks/<id>.qcow2` (read-only), `disks/<id>.json` (written
//! last, so a manifest means the disk is published) and `stages/<name>.<generation>.json`.
//! A generation is a qcow2 whose backing file is its parent's path in the same store.
//! Identifiers are digests of nothing: they are caller-chosen names, and integrity comes
//! from the SHA-256 in each manifest, checked along the whole chain on every open.
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use nestlet_vmm::Backend;
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_DEPTH: usize = 8;

fn invalid(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text.into())
}

pub(crate) fn valid_name(name: &str) -> io::Result<()> {
    let ok = (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    ok.then_some(()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid name {name:?}"),
        )
    })
}

/// One published, immutable disk generation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DiskManifest {
    pub id: String,
    /// The generation this one is layered on; `None` for an imported base.
    pub parent: Option<String>,
    /// The server role this lineage belongs to (for example `node-a`).
    pub role: String,
    pub sha256: String,
    pub bytes: u64,
}

/// A published set of generations, one per role, selectable as a unit.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub name: String,
    pub generation: u64,
    /// Role to disk ID.
    pub disks: BTreeMap<String, String>,
}

/// Keeps a disk pinned: while it is alive the generation cannot be removed.
#[derive(Debug)]
pub struct DiskLease {
    path: PathBuf,
    _pin: File,
}

impl DiskLease {
    /// The verified disk path to pass as `SystemWorkspaceConfig::system_disk`.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug)]
pub struct SystemDiskStore {
    root: PathBuf,
}

fn hash_file(path: &Path) -> io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        total += count as u64;
    }
    let digest = hasher.finalize();
    Ok((digest.iter().map(|b| format!("{b:02x}")).collect(), total))
}

/// The backing file name recorded in a qcow2 header, read without running any tool.
fn backing_of(path: &Path) -> io::Result<Option<PathBuf>> {
    let mut file = File::open(path)?;
    let mut header = [0u8; 20];
    file.read_exact(&mut header)?;
    if &header[..4] != b"QFI\xfb" {
        return Err(invalid(format!("{} is not a qcow2 image", path.display())));
    }
    let offset = u64::from_be_bytes(header[8..16].try_into().unwrap());
    let size = u32::from_be_bytes(header[16..20].try_into().unwrap());
    if offset == 0 || size == 0 {
        return Ok(None);
    }
    if size > 4096 {
        return Err(invalid("implausible backing file name length"));
    }
    let mut name = vec![0u8; size as usize];
    std::os::unix::fs::FileExt::read_exact_at(&file, &mut name, offset)?;
    Ok(Some(PathBuf::from(
        String::from_utf8(name).map_err(|_| invalid("backing file name is not UTF-8"))?,
    )))
}

fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_file_name(format!(
        ".{}.tmp",
        path.file_name().unwrap().to_string_lossy()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

impl SystemDiskStore {
    /// Open or create a store at `root` (owner-only directories).
    pub fn open(root: &Path) -> io::Result<Self> {
        for sub in ["disks", "stages"] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(root.join(sub))?;
        }
        Ok(Self {
            root: fs::canonicalize(root)?,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn disk_path(&self, id: &str) -> PathBuf {
        self.root.join("disks").join(format!("{id}.qcow2"))
    }

    fn manifest_path(&self, id: &str) -> PathBuf {
        self.root.join("disks").join(format!("{id}.json"))
    }

    /// Where a finished overlay is staged before it is verified and published.
    pub(crate) fn staging_path(&self, id: &str) -> PathBuf {
        self.root.join("disks").join(format!(".seal-{id}.tmp"))
    }

    pub fn manifest(&self, id: &str) -> io::Result<DiskManifest> {
        valid_name(id)?;
        let manifest: DiskManifest = serde_json::from_slice(&fs::read(self.manifest_path(id))?)
            .map_err(|error| invalid(format!("manifest of {id}: {error}")))?;
        if manifest.id != id {
            return Err(invalid(format!("manifest of {id} names {}", manifest.id)));
        }
        Ok(manifest)
    }

    fn manifests(&self) -> io::Result<Vec<DiskManifest>> {
        let mut all = Vec::new();
        for entry in fs::read_dir(self.root.join("disks"))? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if let Some(id) = name
                .strip_suffix(".json")
                .filter(|_| !name.starts_with('.'))
            {
                all.push(self.manifest(id)?);
            }
        }
        Ok(all)
    }

    fn publish(&self, manifest: &DiskManifest) -> io::Result<()> {
        write_atomically(
            &self.manifest_path(&manifest.id),
            &serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?,
        )
    }

    /// Register an existing standalone qcow2 as the base of a lineage. The file is copied.
    pub fn import_base(&self, id: &str, role: &str, source: &Path) -> io::Result<DiskManifest> {
        valid_name(id)?;
        valid_name(role)?;
        if self.manifest_path(id).exists() || self.disk_path(id).exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("disk {id} already exists"),
            ));
        }
        let staging = self.staging_path(id);
        let result = (|| {
            let mut from = File::open(source)?;
            let mut to = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staging)?;
            io::copy(&mut from, &mut to)?;
            to.sync_all()?;
            if backing_of(&staging)?.is_some() {
                return Err(invalid(
                    "a base must be a standalone qcow2 without backing file",
                ));
            }
            self.finish(&staging, id, None, role)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&staging);
        }
        result
    }

    /// Hash `staging`, make it read-only, move it into place and publish its manifest.
    fn finish(
        &self,
        staging: &Path,
        id: &str,
        parent: Option<&str>,
        role: &str,
    ) -> io::Result<DiskManifest> {
        let (sha256, bytes) = hash_file(staging)?;
        fs::set_permissions(staging, fs::Permissions::from_mode(0o444))?;
        // hard_link fails if the target exists, so nothing is ever overwritten.
        fs::hard_link(staging, self.disk_path(id))?;
        fs::remove_file(staging)?;
        let manifest = DiskManifest {
            id: id.to_owned(),
            parent: parent.map(str::to_owned),
            role: role.to_owned(),
            sha256,
            bytes,
        };
        self.publish(&manifest)?;
        Ok(manifest)
    }

    /// Move a powered-off overlay into the store as generation `id` on top of `parent`.
    ///
    /// The overlay is checked with the backend (local qcow2 inside the store, bounded chain,
    /// `qemu-img check`) and must name `parent`'s file as its backing file. On failure
    /// nothing is published and the staged file is removed.
    pub(crate) fn adopt(
        &self,
        backend: &dyn Backend,
        overlay: &Path,
        id: &str,
        parent: &str,
        timeout: Duration,
    ) -> io::Result<DiskManifest> {
        valid_name(id)?;
        let role = self.manifest(parent)?.role;
        if self.manifest_path(id).exists() || self.disk_path(id).exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("disk {id} already exists"),
            ));
        }
        let staging = self.staging_path(id);
        let result = (|| {
            if fs::rename(overlay, &staging).is_err() {
                // Different file system: copy, then drop the original.
                let mut from = File::open(overlay)?;
                let mut to = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&staging)?;
                io::copy(&mut from, &mut to)?;
                to.sync_all()?;
                fs::remove_file(overlay)?;
            }
            let backing =
                backing_of(&staging)?.ok_or_else(|| invalid("overlay has no backing file"))?;
            if fs::canonicalize(&backing)? != self.disk_path(parent) {
                return Err(invalid(format!(
                    "overlay is backed by {}, not by parent {parent}",
                    backing.display()
                )));
            }
            backend
                .verify_system_disk(&staging, &self.root, timeout)
                .map_err(|error| {
                    io::Error::new(
                        error.source.kind(),
                        format!("{}: {}", error.stage, error.source),
                    )
                })?;
            self.finish(&staging, id, Some(parent), &role)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&staging);
        }
        result
    }

    /// Verify `id` and every ancestor: manifest present, digest unchanged, backing file equal
    /// to the parent's path, no cycle and at most eight images. Returns the disk path.
    pub fn verify(&self, id: &str) -> io::Result<PathBuf> {
        let mut seen = HashSet::new();
        let mut current = id.to_owned();
        for _ in 0..MAX_DEPTH {
            if !seen.insert(current.clone()) {
                return Err(invalid(format!("cycle at {current}")));
            }
            let manifest = self.manifest(&current)?;
            let path = self.disk_path(&current);
            let (sha256, bytes) = hash_file(&path)?;
            if sha256 != manifest.sha256 || bytes != manifest.bytes {
                return Err(invalid(format!("disk {current} was altered")));
            }
            let backing = backing_of(&path)?;
            match (&manifest.parent, backing) {
                (None, None) => return Ok(self.disk_path(id)),
                (Some(parent), Some(backing)) => {
                    if fs::canonicalize(&backing)? != self.disk_path(parent) {
                        return Err(invalid(format!(
                            "disk {current} is backed by {}, not by parent {parent}",
                            backing.display()
                        )));
                    }
                    current = parent.clone();
                }
                _ => {
                    return Err(invalid(format!(
                        "disk {current} disagrees with its manifest about its parent"
                    )));
                }
            }
        }
        Err(invalid(format!(
            "chain of {id} is deeper than {MAX_DEPTH} images"
        )))
    }

    /// Verify `id` and pin it against removal until the lease is dropped.
    pub fn lease(&self, id: &str) -> io::Result<DiskLease> {
        let path = self.verify(id)?;
        let file = File::open(&path)?;
        flock(&file, FlockOperation::NonBlockingLockShared).map_err(|error| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("disk {id} is being removed: {error}"),
            )
        })?;
        Ok(DiskLease { path, _pin: file })
    }

    /// Remove a generation nobody depends on: no descendant, no stage, no live lease.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        self.manifest(id)?;
        if let Some(child) = self
            .manifests()?
            .iter()
            .find(|m| m.parent.as_deref() == Some(id))
        {
            return Err(io::Error::other(format!(
                "disk {id} is the parent of {}",
                child.id
            )));
        }
        for stage in self.all_stages()? {
            if stage.disks.values().any(|disk| disk == id) {
                return Err(io::Error::other(format!(
                    "disk {id} is part of stage {} generation {}",
                    stage.name, stage.generation
                )));
            }
        }
        let file = File::open(self.disk_path(id))?;
        flock(&file, FlockOperation::NonBlockingLockExclusive).map_err(|_| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("disk {id} is in use by a running machine"),
            )
        })?;
        // Unpublish first: a crash leaves an unreferenced file, never a manifest without a disk.
        fs::remove_file(self.manifest_path(id))?;
        fs::remove_file(self.disk_path(id))
    }

    fn all_stages(&self) -> io::Result<Vec<Stage>> {
        let mut all = Vec::new();
        for entry in fs::read_dir(self.root.join("stages"))? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.ends_with(".json") {
                continue;
            }
            let stage: Stage =
                serde_json::from_slice(&fs::read(self.root.join("stages").join(&name))?)
                    .map_err(|error| invalid(format!("stage {name}: {error}")))?;
            all.push(stage);
        }
        Ok(all)
    }

    /// Publish a new generation of stage `name` mapping each role to a verified disk.
    ///
    /// All disks are verified first; the generation file is created atomically and never
    /// overwritten, so the previous generation stays selectable and a failure publishes
    /// nothing.
    pub fn publish_stage(&self, name: &str, disks: BTreeMap<String, String>) -> io::Result<Stage> {
        valid_name(name)?;
        if disks.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a stage needs at least one disk",
            ));
        }
        for (role, id) in &disks {
            valid_name(role)?;
            self.verify(id)?;
            if self.manifest(id)?.role != *role {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "disk {id} belongs to role {}, not {role}",
                        self.manifest(id)?.role
                    ),
                ));
            }
        }
        loop {
            let generation = self
                .all_stages()?
                .iter()
                .filter(|stage| stage.name == name)
                .map(|stage| stage.generation)
                .max()
                .unwrap_or(0)
                + 1;
            let stage = Stage {
                name: name.to_owned(),
                generation,
                disks: disks.clone(),
            };
            let target = self
                .root
                .join("stages")
                .join(format!("{name}.{generation}.json"));
            let tmp = self
                .root
                .join("stages")
                .join(format!(".{name}.{generation}.tmp"));
            fs::write(
                &tmp,
                serde_json::to_vec_pretty(&stage).map_err(io::Error::other)?,
            )?;
            match fs::hard_link(&tmp, &target) {
                Ok(()) => {
                    fs::remove_file(&tmp)?;
                    return Ok(stage);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    fs::remove_file(&tmp)?;
                }
                Err(error) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(error);
                }
            }
        }
    }

    /// The newest generation of `name`, or the given one (use it to roll back).
    pub fn stage(&self, name: &str, generation: Option<u64>) -> io::Result<Stage> {
        valid_name(name)?;
        let mut stages: Vec<_> = self
            .all_stages()?
            .into_iter()
            .filter(|s| s.name == name)
            .collect();
        stages.sort_by_key(|stage| stage.generation);
        match generation {
            Some(wanted) => stages.into_iter().find(|s| s.generation == wanted),
            None => stages.pop(),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no such stage {name}")))
    }
}

#[cfg(test)]
#[path = "../tests/unit/system_disks.rs"]
mod tests;
