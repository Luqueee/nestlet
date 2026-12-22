//! The files of one build: the input and output volumes of the build VM and the cache.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::flock::{Locked, try_lock};

const MIB: u64 = 1 << 20;

/// The private directory of one build; removed when dropped.
#[derive(Debug)]
pub(crate) struct BuildDir(PathBuf);

impl BuildDir {
    /// `<root>/work/<random>`; `root` is the host's build directory.
    pub(crate) fn create(root: &Path) -> io::Result<Self> {
        use io::Read;
        let mut bytes = [0u8; 8];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let name: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = root.join("work").join(name);
        fs::create_dir_all(path.join("in/layouts"))?;
        Ok(Self(path))
    }

    /// What the build VM sees under `/in`.
    pub(crate) fn input(&self) -> PathBuf {
        self.0.join("in")
    }

    pub(crate) fn input_image(&self) -> PathBuf {
        self.0.join("in.img")
    }

    pub(crate) fn output_image(&self) -> PathBuf {
        self.0.join("out.img")
    }

    pub(crate) fn result(&self) -> PathBuf {
        self.0.join("image.tar")
    }

    /// A file of this build that its caller names.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Exclusive use of the build cache, which one build VM at a time mounts writable. Hosts that
/// share a store share the cache, so this is a lock on a file rather than a mutex; the kernel
/// drops it with the process.
#[derive(Debug)]
pub(crate) struct CacheLock(#[allow(dead_code)] Locked);

/// The cache's lock, or `None` while another build or host holds it.
pub(crate) fn try_lock_cache(root: &Path) -> io::Result<Option<CacheLock>> {
    fs::create_dir_all(root)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(root.join("cache.lock"))?;
    Ok(try_lock(file)?.map(CacheLock))
}

fn run(mut command: Command) -> io::Result<()> {
    let program = command.get_program().to_owned();
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = nestlet_vmm::spawn_owned(command)?.wait_with_output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{:?} failed: {}",
        program,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

fn sparse_file(path: &Path, bytes: u64) -> io::Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.set_len(bytes)
}

pub(crate) fn tree_bytes(path: &Path) -> io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        total += if metadata.is_dir() {
            tree_bytes(&entry.path())?
        } else {
            metadata.len()
        };
    }
    Ok(total)
}

/// An ext4 image holding `directory`, made without privileges.
pub(crate) fn image_of(directory: &Path, image: &Path) -> io::Result<()> {
    let bytes = tree_bytes(directory)?;
    // Room for the file system's own structures and some slack.
    sparse_file(image, (bytes + bytes / 4 + 64 * MIB).next_multiple_of(MIB))?;
    let mut command = Command::new(crate::host::tool("mkfs.ext4", None)?);
    command
        .args(["-q", "-F", "-m", "0", "-d"])
        .arg(directory)
        .arg(image);
    run(command)
}

pub(crate) fn blank_image(image: &Path, bytes: u64) -> io::Result<()> {
    sparse_file(image, bytes)?;
    let mut command = Command::new(crate::host::tool("mkfs.ext4", None)?);
    command.args(["-q", "-F", "-m", "0"]).arg(image);
    run(command)
}

/// Copies `/<name>` out of an ext4 image.
pub(crate) fn extract(image: &Path, name: &str, to: &Path) -> io::Result<()> {
    let mut command = Command::new(crate::host::tool("debugfs", None)?);
    command
        .arg("-R")
        .arg(format!("dump -p /{name} {}", to.display()))
        .arg(image);
    run(command)?;
    if to.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("the build left no {name}"),
        ))
    }
}

/// The persistent BuildKit cache, created on first use. Returns its path. The caller holds
/// the [`CacheLock`], so no other host creates it at the same time.
pub(crate) fn cache_image(root: &Path, bytes: u64) -> io::Result<PathBuf> {
    let path = root.join("cache.img");
    if !path.exists() {
        fs::create_dir_all(root)?;
        let partial = root.join("cache.img.partial");
        let _ = fs::remove_file(&partial);
        blank_image(&partial, bytes)?;
        fs::rename(&partial, &path)?;
    }
    Ok(path)
}

/// Bytes the cache holds on disk, and removal of it.
pub(crate) fn remove_cache(root: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    let path = root.join("cache.img");
    match fs::metadata(&path) {
        Ok(metadata) => {
            fs::remove_file(&path)?;
            Ok(metadata.blocks() * 512)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    }
}

/// `(cached, total)` from the one line `nestlet-build` prints on success.
pub(crate) fn summary(stdout: &str) -> Option<(u32, u32)> {
    let line = stdout
        .lines()
        .find_map(|line| line.strip_prefix("NESTLET-BUILD "))?;
    let value = |key: &str| {
        line.split_whitespace()
            .find_map(|part| part.strip_prefix(key)?.strip_prefix('='))?
            .parse()
            .ok()
    };
    Some((value("cached")?, value("total")?))
}

#[cfg(test)]
#[path = "../../tests/unit/build_stage.rs"]
mod tests;
