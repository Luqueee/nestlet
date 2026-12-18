//! Durable data volumes: named raw ext4 images that outlive machines and belong to at most
//! one running machine at a time.
//!
//! Layout under `<store>/volumes`: `<name>.img` (the data), `<name>.json` (written last, so a
//! manifest means the volume exists) and a `.lock` file that serializes creation and removal.
//! Ownership is an exclusive `flock` on the image held by a [`VolumeLease`]; the kernel drops
//! it when the host process ends, so a crashed owner never leaves a volume locked.
use crate::host_grpc::reason::{self, ErrorReason};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use crate::system_disks::{is_current, valid_name};

/// Smallest volume `mkfs.ext4` formats with a journal.
pub const MIN_VOLUME_BYTES: u64 = 16 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VolumeLimits {
    /// Largest single volume.
    pub max_volume_bytes: u64,
    /// Sum of the sizes of all volumes on the host.
    pub total_bytes: u64,
}

impl Default for VolumeLimits {
    fn default() -> Self {
        Self {
            max_volume_bytes: 64 << 30,
            total_bytes: 256 << 30,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VolumeManifest {
    pub name: String,
    pub bytes: u64,
    /// Issued at creation and never reused, so a volume created again under the same name is
    /// told apart from the one a handle was issued for.
    pub id: String,
}

fn stale(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("the handle of volume {name} is stale: it was removed and created again"),
    )
}

fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Exclusive ownership of one volume's image. Dropping it releases the volume.
#[derive(Debug)]
pub struct VolumeLease {
    path: PathBuf,
    _lock: Locked,
}

/// A held `flock`, released explicitly when dropped. Closing the file is not enough: a child
/// process forked elsewhere before its `exec` shares the open file description, and the lock
/// lives until every copy is closed.
#[derive(Debug)]
struct Locked(File);

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

impl VolumeLease {
    /// The image to attach as a raw writable disk.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug)]
pub struct VolumeStore {
    root: PathBuf,
    limits: VolumeLimits,
}

fn busy(name: &str) -> io::Error {
    reason::io_error(
        io::ErrorKind::ResourceBusy,
        ErrorReason::VolumeInUse,
        format!("volume in use: {name}"),
        &[("volume", name)],
    )
}

/// A non-blocking exclusive lock; `Ok(None)` when another owner holds it.
fn try_lock(file: File) -> io::Result<Option<Locked>> {
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(Locked(file))),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl VolumeStore {
    /// Open or create the volume directory under a system disk store root, removing what a
    /// creation that did not finish left behind. A creation by another host holds the lock for
    /// as long as it runs, so while the lock is taken there is nothing to sweep and nothing
    /// is touched.
    pub fn open(store_root: &Path, limits: VolumeLimits) -> io::Result<Self> {
        let root = store_root.join("volumes");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
        let store = Self {
            root: fs::canonicalize(root)?,
            limits,
        };
        if let Some(_guard) = store.try_guard()? {
            for entry in fs::read_dir(&store.root)? {
                let entry = entry?;
                if entry.file_name().to_string_lossy().starts_with(".create-") {
                    fs::remove_file(entry.path())?;
                }
            }
        }
        Ok(store)
    }

    pub fn limits(&self) -> VolumeLimits {
        self.limits
    }

    fn image(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.img"))
    }

    fn manifest_path(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.json"))
    }

    fn lock_file(&self) -> io::Result<File> {
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join(".lock"))
    }

    /// Serializes creation and removal across threads and processes.
    fn guard(&self) -> io::Result<Locked> {
        let file = self.lock_file()?;
        flock(&file, FlockOperation::LockExclusive)?;
        Ok(Locked(file))
    }

    /// The lock, or `None` while another thread or process holds it.
    fn try_guard(&self) -> io::Result<Option<Locked>> {
        try_lock(self.lock_file()?)
    }

    pub fn manifest(&self, name: &str) -> io::Result<VolumeManifest> {
        valid_name(name)?;
        let bytes = fs::read(self.manifest_path(name)).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(io::ErrorKind::NotFound, format!("no volume named {name}"))
            } else {
                error
            }
        })?;
        serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("manifest of volume {name}: {error}"),
            )
        })
    }

    fn total(&self) -> io::Result<u64> {
        let mut total = 0;
        for entry in fs::read_dir(&self.root)? {
            let file = entry?.file_name().to_string_lossy().into_owned();
            if let Some(name) = file
                .strip_suffix(".json")
                .filter(|_| !file.starts_with('.'))
            {
                total += self.manifest(name)?.bytes;
            }
        }
        Ok(total)
    }

    /// Create an empty ext4 volume of `bytes`. Nothing is visible until it is complete.
    pub fn create(&self, name: &str, bytes: u64) -> io::Result<VolumeManifest> {
        valid_name(name)?;
        if bytes < MIN_VOLUME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a volume is at least {MIN_VOLUME_BYTES} bytes"),
            ));
        }
        if bytes > self.limits.max_volume_bytes {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                format!(
                    "{bytes} bytes exceeds the {} byte volume limit",
                    self.limits.max_volume_bytes
                ),
            ));
        }
        let _guard = self.guard()?;
        if self.manifest_path(name).exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("volume {name} already exists"),
            ));
        }
        if self.total()?.saturating_add(bytes) > self.limits.total_bytes {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "the host's volume quota is exhausted",
            ));
        }
        let temporary = self.root.join(format!(".create-{name}.img"));
        let image = self.image(name);
        let built = (|| {
            let file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temporary)?;
            file.set_len(bytes)?;
            file.sync_all()?;
            drop(file);
            let output = Command::new("mkfs.ext4")
                .args(["-q", "-F", "-m", "0"])
                .args([
                    "-E",
                    "root_owner=0:0,lazy_itable_init=1,lazy_journal_init=1",
                ])
                .arg(&temporary)
                .output()
                .map_err(|error| io::Error::new(error.kind(), format!("run mkfs.ext4: {error}")))?;
            if !output.status.success() {
                return Err(io::Error::other(format!(
                    "mkfs.ext4 failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            File::open(&temporary)?.sync_all()?;
            // An image without a manifest is what a creation that died before publishing
            // left; nothing can own it, and a live creation holds the lock we hold now.
            match fs::remove_file(&image) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            // hard_link never overwrites.
            fs::hard_link(&temporary, &image)?;
            fs::remove_file(&temporary)?;
            let manifest = VolumeManifest {
                name: name.to_owned(),
                bytes,
                id: random_id()?,
            };
            self.publish(&manifest).inspect_err(|_| {
                let _ = fs::remove_file(&image);
            })?;
            Ok(manifest)
        })();
        if built.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        built
    }

    fn publish(&self, manifest: &VolumeManifest) -> io::Result<()> {
        let path = self.manifest_path(&manifest.name);
        let temporary = self.root.join(format!(".create-{}.json", manifest.name));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?)?;
        file.sync_all()?;
        let linked = fs::hard_link(&temporary, path);
        let _ = fs::remove_file(&temporary);
        linked
    }

    /// The volume and whether a machine currently owns it. A non-empty `id` must be the one
    /// the volume was created with.
    pub fn open_volume(&self, name: &str, id: &str) -> io::Result<(VolumeManifest, bool)> {
        let manifest = self.manifest(name)?;
        if !id.is_empty() && manifest.id != id {
            return Err(stale(name));
        }
        let free = try_lock(File::open(self.image(name))?)?.is_some();
        Ok((manifest, !free))
    }

    /// Take exclusive ownership of the volume for a machine. A non-empty `id` must be the one
    /// the volume was created with.
    pub fn lease(&self, name: &str, id: &str) -> io::Result<VolumeLease> {
        let manifest = self.manifest(name)?;
        if !id.is_empty() && manifest.id != id {
            return Err(stale(name));
        }
        let path = self.image(name);
        let Some(lock) = try_lock(File::open(&path)?)? else {
            return Err(busy(name));
        };
        // A removal that finished after the manifest was read leaves this lock on a file
        // nobody can name, or on the image of a volume created again under the name.
        if !is_current(&lock.0, &path)? || self.manifest(name)?.id != manifest.id {
            return Err(stale(name));
        }
        Ok(VolumeLease { path, _lock: lock })
    }

    /// Delete an unmounted volume and its data. A non-empty `id` must be the one the volume
    /// was created with.
    pub fn remove(&self, name: &str, id: &str) -> io::Result<VolumeManifest> {
        let _guard = self.guard()?;
        let manifest = self.manifest(name)?;
        if !id.is_empty() && manifest.id != id {
            return Err(stale(name));
        }
        let Some(_image) = try_lock(File::open(self.image(name))?)? else {
            return Err(busy(name));
        };
        fs::remove_file(self.manifest_path(name))?;
        fs::remove_file(self.image(name))?;
        Ok(manifest)
    }
}

/// Validate the guest paths of one machine's mounts: absolute, normalized, never `/`, no
/// traversal, and none equal to or inside another.
pub fn check_mount_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> io::Result<()> {
    let invalid = |text: String| io::Error::new(io::ErrorKind::InvalidInput, text);
    let paths: Vec<&str> = paths.into_iter().collect();
    for path in &paths {
        let ok = path.len() <= 255
            && path.starts_with('/')
            && *path != "/"
            && !path.ends_with('/')
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'/'))
            && path[1..]
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if !ok {
            return Err(invalid(format!("invalid mount path {path:?}")));
        }
    }
    for (index, path) in paths.iter().enumerate() {
        for other in &paths[index + 1..] {
            let nested = |outer: &str, inner: &str| {
                inner == outer
                    || inner
                        .strip_prefix(outer)
                        .is_some_and(|r| r.starts_with('/'))
            };
            if nested(path, other) || nested(other, path) {
                return Err(invalid(format!("mounts {path} and {other} overlap")));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/volumes.rs"]
mod tests;
