use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use crate::DiskFormat;
use nestlet_images::GuestArch;
use rustix::fs::{CWD, Mode, OFlags, RenameFlags, open, openat, renameat_with};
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
    /// File name of the cached disk, from the disk format.
    disk: String,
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
    if !metadata.is_file() || (readonly && metadata.permissions().mode() & 0o7777 != 0o444) {
        return Err(invalid("cache file is not a read-only regular file"));
    }
    Ok(())
}

fn open_file(dir: &File, name: &str) -> io::Result<File> {
    Ok(openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

/// Hash every byte of the disk, bound to the cache key.
fn checksum(key: &str, mut disk: &File) -> io::Result<String> {
    let mut hash = Sha256::new();
    hash.update(key.as_bytes());
    io::copy(&mut disk, &mut hash)?;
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
fn record(key: &str, disk: &File) -> io::Result<String> {
    if verity::enable(disk)? {
        let digest = verity::measure(disk)?.ok_or_else(|| invalid("sealed disk has no digest"))?;
        Ok(format!("verity-v1:{}", bind(key, &digest)))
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
    let file: File = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into();
    digest_file(file)
}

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
        let _root = open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let root = if canonicalize {
            fs::canonicalize(root)?
        } else {
            root.to_owned()
        };
        let base: File = open(
            output_base,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
        regular(&base, false)?;
        let mut base_hash = Sha256::new();
        io::copy(&mut &base, &mut base_hash)?;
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
            disk: format!("disk.{}", format.extension()),
        })
    }

    /// Where the disk goes inside a staging directory.
    pub(super) fn staged_disk(&self, staged: &Path) -> PathBuf {
        staged.join(&self.disk)
    }

    pub(super) fn stage(&self) -> io::Result<tempfile::TempDir> {
        tempfile::Builder::new()
            .prefix(".nestlet-stage-")
            .tempdir_in(&self.staging)
    }

    pub(super) fn lookup(&self) -> io::Result<Option<PathBuf>> {
        let path = self.root.join(&self.key);
        let dir: File = match open(
            &path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd.into(),
            Err(error) if error == rustix::io::Errno::NOENT => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        // 0555 is the legacy mode; new entries are 0700 so the owner can remove them.
        if !matches!(dir.metadata()?.permissions().mode() & 0o7777, 0o555 | 0o700) {
            return Err(invalid("cache directory has unexpected permissions"));
        }
        let disk = open_file(&dir, &self.disk)?;
        regular(&disk, true)?;
        let mut record = open_file(&dir, "checksum")?;
        regular(&record, true)?;
        let mut stored = String::new();
        Read::take(&mut record, 128).read_to_string(&mut stored)?;
        verify(&self.key, &disk, &stored)?;
        Ok(Some(path.join(&self.disk)))
    }

    pub(super) fn publish(&self, staged: &Path) -> io::Result<PathBuf> {
        let dir: File = open(
            staged,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
        let original_mode = dir.metadata()?.permissions().mode() & 0o7777;
        let disk = open_file(&dir, &self.disk)?;
        regular(&disk, false)?;
        let digest = record(&self.key, &disk)?;
        // Make the contents durable before the entry becomes visible under its final name.
        disk.sync_all()?;
        disk.set_permissions(fs::Permissions::from_mode(0o444))?;
        regular(&disk, true)?;
        let mut record: File = openat(
            &dir,
            "checksum",
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?
        .into();
        record.write_all(digest.as_bytes())?;
        record.sync_all()?;
        record.set_permissions(fs::Permissions::from_mode(0o444))?;
        regular(&record, true)?;
        drop(record);
        fs::write(staged.join("image"), &self.image)?;
        dir.set_permissions(fs::Permissions::from_mode(0o700))?;
        let result = (|| {
            dir.sync_all()?;
            if dir.metadata()?.permissions().mode() & 0o7777 != 0o700 {
                return Err(invalid("cache directory is not owner-private"));
            }
            renameat_with(
                CWD,
                staged,
                CWD,
                self.root.join(&self.key),
                RenameFlags::NOREPLACE,
            )
            .map_err(io::Error::from)
        })();
        match result {
            Ok(()) => {
                // The entry is already visible and its contents are durable. If this
                // directory sync fails, a crash can only lose the entry (a later
                // miss), so it must not turn a published entry into an error.
                let _ = File::open(&self.root).and_then(|root| root.sync_all());
                Ok(self.root.join(&self.key).join(&self.disk))
            }
            Err(error) => {
                if let Err(restore) = dir.set_permissions(fs::Permissions::from_mode(original_mode))
                {
                    return Err(io::Error::new(
                        error.kind(),
                        format!("{error}; restoring staged directory permissions: {restore}"),
                    ));
                }
                if error.kind() == io::ErrorKind::AlreadyExists {
                    self.lookup()?
                        .ok_or_else(|| invalid("winning cache entry disappeared"))
                } else {
                    Err(error)
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/oci_cache.rs"]
mod tests;
