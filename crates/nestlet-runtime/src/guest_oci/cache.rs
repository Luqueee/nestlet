use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::DiskFormat;
use nestlet_images::{
    GuestArch,
    layout::{self, open_file, open_unlinked},
};
use nestlet_vmm::sys::{self, PrivateFile};
use sha2::{Digest, Sha256};

#[cfg(target_os = "linux")]
mod verity;
/// Where fs-verity does not exist, no cached disk is sealed and every reuse
/// verifies the whole disk by hash.
#[cfg(not(target_os = "linux"))]
#[path = "cache/no_verity.rs"]
mod verity;

pub(super) struct CacheEntry {
    root: PathBuf,
    /// Where entries are assembled, on the file system of `root`.
    staging: PathBuf,
    /// The digest of the image, recorded with the disk so that both can go together.
    image: String,
    key: String,
    format: DiskFormat,
}

pub(super) struct CacheInputs<'a> {
    pub(super) root: &'a Path,
    pub(super) staging: &'a Path,
    pub(super) manifest_digest: &'a str,
    pub(super) output_base: &'a Path,
    pub(super) limits: nestlet_images::MaterializeLimits,
    pub(super) guest_inputs: &'a [&'a Path],
    pub(super) arch: GuestArch,
    pub(super) format: DiskFormat,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn regular(file: &File, readonly: bool) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || (readonly && !access::is_read_only(&metadata)) {
        return Err(invalid("cache file is not a read-only regular file"));
    }
    Ok(())
}

/// Who can open and change an entry, and how it gets its name.
#[cfg(unix)]
mod access {
    use std::{
        fs::{File, Metadata, Permissions},
        io,
        os::unix::fs::PermissionsExt,
        path::Path,
    };

    use rustix::fs::{CWD, RenameFlags, renameat_with};

    fn mode(meta: &Metadata) -> u32 {
        meta.permissions().mode() & 0o7777
    }

    pub(super) fn is_read_only(meta: &Metadata) -> bool {
        mode(meta) == 0o444
    }

    pub(super) fn check_private(dir: &File) -> io::Result<()> {
        // 0555 is the legacy mode; new entries are 0700 so the owner can remove them.
        if !matches!(mode(&dir.metadata()?), 0o555 | 0o700) {
            return Err(super::invalid("cache directory has unexpected permissions"));
        }
        Ok(())
    }

    /// Make the directory `from`, open as `dir`, private and durable and name it `to`, which
    /// must not exist.
    pub(super) fn publish(dir: File, from: &Path, to: &Path) -> io::Result<()> {
        let original = mode(&dir.metadata()?);
        dir.set_permissions(Permissions::from_mode(0o700))?;
        let result = (|| {
            dir.sync_all()?;
            if mode(&dir.metadata()?) != 0o700 {
                return Err(super::invalid("cache directory is not owner-private"));
            }
            renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(io::Error::from)
        })();
        let Err(error) = result else { return Ok(()) };
        match dir.set_permissions(Permissions::from_mode(original)) {
            Ok(()) => Err(error),
            Err(restore) => Err(io::Error::other(format!(
                "{error}; restoring staged directory permissions: {restore}"
            ))),
        }
    }
}

/// On Windows an entry takes the access of the cache directory, which is private.
#[cfg(windows)]
mod access {
    use std::{
        fs::{self, Metadata},
        io,
        path::Path,
    };

    use nestlet_images::layout::LayoutDir;

    pub(super) fn is_read_only(meta: &Metadata) -> bool {
        meta.permissions().readonly()
    }

    pub(super) fn check_private(_: &LayoutDir) -> io::Result<()> {
        Ok(())
    }

    /// Name the directory `from`, open as `dir`, `to`, which must not exist.
    pub(super) fn publish(dir: LayoutDir, from: &Path, to: &Path) -> io::Result<()> {
        // Windows moves no directory that is open.
        drop(dir);
        match fs::rename(from, to) {
            // It replaces no directory with files in it either, but says so in several ways.
            Err(_) if to.exists() => Err(io::ErrorKind::AlreadyExists.into()),
            result => result,
        }
    }
}

/// Hash every byte of the disk, bound to the cache key.
fn checksum(key: &str, mut disk: &File) -> io::Result<String> {
    let mut hash = Sha256::new();
    hash.update(key.as_bytes());
    io::copy(&mut disk, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// [`checksum`] of a raw disk: its length and what it holds outside its holes.
fn sparse_checksum(key: &str, disk: &File) -> io::Result<String> {
    let mut hash = Sha256::new();
    hash.update(key.as_bytes());
    hash.update(disk.metadata()?.len().to_be_bytes());
    crate::sparse::hash_blocks(&mut hash, disk)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Bind the kernel-verified fs-verity digest to the cache key.
fn bind(key: &str, digest: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(key.as_bytes());
    hash.update(digest);
    format!("{:x}", hash.finalize())
}

/// Seal the disk when the file system can verify it and return its record.
///
/// Sealing needs a writable mode, so call this before making the file read-only.
fn record(key: &str, disk: &File, format: DiskFormat) -> io::Result<String> {
    if verity::enable(disk)? {
        let digest = verity::measure(disk)?.ok_or_else(|| invalid("sealed disk has no digest"))?;
        Ok(format!("verity-v1:{}", bind(key, &digest)))
    } else if format == DiskFormat::Raw {
        Ok(format!("sparse-v1:{}", sparse_checksum(key, disk)?))
    } else {
        Ok(format!("sha256-v1:{}", checksum(key, disk)?))
    }
}

/// Check the disk against its stored record: the kernel digest for a sealed
/// disk, a full hash otherwise.
fn verify(key: &str, disk: &File, stored: &str) -> io::Result<()> {
    let matches = match stored.split_once(':') {
        Some(("verity-v1", hex)) => {
            let digest = verity::measure(disk)?
                .ok_or_else(|| invalid("cached disk lost its fs-verity seal"))?;
            hex == bind(key, &digest)
        }
        Some(("sha256-v1", hex)) => hex == checksum(key, disk)?,
        Some(("sparse-v1", hex)) => hex == sparse_checksum(key, disk)?,
        _ => return Err(invalid("unknown cache record")),
    };
    if matches {
        Ok(())
    } else {
        Err(invalid("cache checksum mismatch"))
    }
}

/// Hash a regular file that may not be a symlink, bound to its length.
fn file_digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = open_unlinked(path)?;
    regular(&file, false)?;
    let mut hash = Sha256::new();
    hash.update(file.metadata()?.len().to_be_bytes());
    io::copy(&mut file, &mut hash)?;
    Ok(hash.finalize().into())
}

/// [`file_digest`] of an open file, whose position others may share.
#[cfg(target_os = "linux")]
fn digest_file(file: File) -> io::Result<[u8; 32]> {
    use std::os::unix::fs::FileExt;
    regular(&file, false)?;
    let mut hash = Sha256::new();
    hash.update(file.metadata()?.len().to_be_bytes());
    let mut offset = 0;
    let mut buffer = [0; 65536];
    loop {
        let count = file.read_at(&mut buffer, offset)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        offset += count as u64;
    }
    Ok(hash.finalize().into())
}

impl CacheEntry {
    /// Compute the key for one verified image.
    ///
    /// `guest_inputs` are the files that decide what the preparation guest
    /// writes (kernel, initramfs, boot disk), in a fixed order chosen by the
    /// caller. Their contents, not their paths, enter the key, so a changed
    /// helper or kernel cannot reuse a disk built by the old one. The guest
    /// architecture and the disk format enter it too, so entries built for
    /// different backends are never confused.
    pub(super) fn new(
        root: &Path,
        manifest_digest: &str,
        output_base: &Path,
        limits: nestlet_images::MaterializeLimits,
        guest_inputs: &[&Path],
        arch: GuestArch,
        format: DiskFormat,
    ) -> io::Result<Self> {
        Self::new_at(
            CacheInputs {
                root,
                staging: root,
                manifest_digest,
                output_base,
                limits,
                guest_inputs,
                arch,
                format,
            },
            true,
            file_digest,
        )
    }

    #[cfg(target_os = "linux")]
    pub(super) fn new_volatile(
        inputs: CacheInputs<'_>,
        storage: &crate::RuntimeStorage,
        owner: &nestlet_vmm::ProcessOwner,
    ) -> io::Result<Self> {
        Self::new_at(inputs, false, |path| {
            let file = match storage.relative_path(path) {
                Ok(relative) => storage.open_file(relative, crate::StorageFileMode::Read)?,
                Err(_) => owner.engine_asset(path)?,
            };
            digest_file(file)
        })
    }

    fn new_at(
        inputs: CacheInputs<'_>,
        canonicalize: bool,
        digest: impl Fn(&Path) -> io::Result<[u8; 32]>,
    ) -> io::Result<Self> {
        let CacheInputs {
            root,
            staging,
            manifest_digest,
            output_base,
            limits,
            guest_inputs,
            arch,
            format,
        } = inputs;
        let _root = layout::open(root)?;
        let root = if canonicalize {
            sys::canonicalize(root)?
        } else {
            root.to_owned()
        };
        let base = open_unlinked(output_base)?;
        regular(&base, false)?;
        let mut base_hash = Sha256::new();
        match format {
            DiskFormat::Raw => crate::sparse::hash_blocks(&mut base_hash, &base)?,
            DiskFormat::Qcow2 => io::copy(&mut &base, &mut base_hash).map(|_| ())?,
        }
        let mut hash = Sha256::new();
        hash.update(format!(
            "nestlet-oci-cache\0key-v3\0{arch}\0modes-v2\0{}\0ext4\0metadata-size-v1\0",
            format.extension()
        ));
        hash.update((guest_inputs.len() as u64).to_be_bytes());
        for input in guest_inputs {
            hash.update(digest(input)?);
        }
        hash.update((manifest_digest.len() as u64).to_be_bytes());
        hash.update(manifest_digest.as_bytes());
        hash.update(serde_json::to_vec(&limits).map_err(io::Error::other)?);
        hash.update(base_hash.finalize());
        Ok(Self {
            root,
            staging: staging.to_owned(),
            image: manifest_digest.to_owned(),
            key: format!("{:x}", hash.finalize()),
            format,
        })
    }

    /// File name of the cached disk.
    fn disk(&self) -> String {
        format!("disk.{}", self.format.extension())
    }

    /// Where the disk goes inside a staging directory.
    pub(super) fn staged_disk(&self, staged: &Path) -> PathBuf {
        staged.join(self.disk())
    }

    pub(super) fn stage(&self) -> io::Result<tempfile::TempDir> {
        tempfile::Builder::new()
            .prefix(".nestlet-stage-")
            .tempdir_in(&self.staging)
    }

    pub(super) fn lookup(&self) -> io::Result<Option<PathBuf>> {
        let path = self.root.join(&self.key);
        let dir = match layout::open(&path) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        access::check_private(&dir)?;
        let disk = open_file(&dir, &self.disk())?;
        regular(&disk, true)?;
        let mut record = open_file(&dir, "checksum")?;
        regular(&record, true)?;
        let mut stored = String::new();
        Read::take(&mut record, 128).read_to_string(&mut stored)?;
        verify(&self.key, &disk, &stored)?;
        Ok(Some(path.join(self.disk())))
    }

    pub(super) fn publish(&self, staged: &Path) -> io::Result<PathBuf> {
        let dir = layout::open(staged)?;
        let disk = open_file(&dir, &self.disk())?;
        regular(&disk, false)?;
        let digest = record(&self.key, &disk, self.format)?;
        // Make the contents durable before the entry becomes visible under its final name.
        let disk_path = self.staged_disk(staged);
        sys::sync_file(&disk_path)?;
        sys::set_read_only(&disk_path)?;
        regular(&disk, true)?;
        drop(disk);
        let record_path = staged.join("checksum");
        let mut record = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .private()
            .open(&record_path)?;
        record.write_all(digest.as_bytes())?;
        record.sync_all()?;
        sys::set_read_only(&record_path)?;
        regular(&record, true)?;
        drop(record);
        fs::write(staged.join("image"), &self.image)?;
        match access::publish(dir, staged, &self.root.join(&self.key)) {
            Ok(()) => {
                // The entry is already visible and its contents are durable. If this
                // directory sync fails, a crash can only lose the entry (a later
                // miss), so it must not turn a published entry into an error.
                let _ = sys::sync_dir(&self.root);
                Ok(self.root.join(&self.key).join(self.disk()))
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => self
                .lookup()?
                .ok_or_else(|| invalid("winning cache entry disappeared")),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/oci_cache.rs"]
mod tests;
