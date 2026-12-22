//! Frozen disk views of running machines, kept alive by reference.
//!
//! A view is a hard link to a qcow2 layer that no machine writes to any more. Layers
//! created for a capture record the link as their backing file, so each view must keep its
//! predecessor's name alive: a handle holds its parent, and dropping the last handle removes
//! the name.
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A running machine's disk and memory at one paused instant.
///
/// Holds secrets: guest memory can contain credentials. Files are private to the owner.
#[derive(Debug)]
pub struct Checkpoint {
    /// The disk at the pause; a valid system disk for a machine restored from this checkpoint.
    pub view: Arc<FrozenDisk>,
    /// Memory and device state.
    pub memory: PathBuf,
    /// Firmware variable store at the pause.
    pub vars: PathBuf,
}

/// Where a restored machine's memory and firmware variables come from.
#[derive(Clone, Debug)]
pub struct MemoryImage {
    pub memory: PathBuf,
    pub vars: PathBuf,
}

#[derive(Debug)]
pub struct FrozenDisk {
    path: PathBuf,
    /// The view this one's backing chain passes through.
    _parent: Option<Arc<FrozenDisk>>,
    #[cfg(target_os = "linux")]
    storage: Option<Arc<crate::RuntimeStorage>>,
}

impl FrozenDisk {
    /// Link `layer` as a new view in `<root>/captures`. `parent` is the view `layer` backs
    /// onto, if any.
    pub(crate) fn link(
        root: &Path,
        layer: &Path,
        parent: Option<Arc<FrozenDisk>>,
    ) -> io::Result<Arc<Self>> {
        let directory = root.join("captures");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let path = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!("{}-{id}.frozen", std::process::id()));
            match fs::hard_link(layer, &path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!(
                            "link {} into {}: {error}",
                            layer.display(),
                            directory.display()
                        ),
                    ));
                }
            }
        };
        Ok(Arc::new(Self {
            path,
            _parent: parent,
            #[cfg(target_os = "linux")]
            storage: None,
        }))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn link_owned(
        storage: Arc<crate::RuntimeStorage>,
        root: &Path,
        layer: &Path,
        parent: Option<Arc<FrozenDisk>>,
    ) -> io::Result<Arc<Self>> {
        let directory = root.join("captures");
        storage.create_dir_all(storage.relative_path(&directory)?)?;
        let source = storage.relative_path(layer)?;
        let path = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!("{}-{id}.frozen", std::process::id()));
            match storage.link_file(source, storage.relative_path(&path)?) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        Ok(Arc::new(Self {
            path,
            _parent: parent,
            storage: Some(storage),
        }))
    }

    /// The immutable view; a valid system disk for a new machine.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where the live layer that follows this view is created.
    pub(crate) fn top_path(&self) -> PathBuf {
        self.path.with_extension("top")
    }
}

impl Drop for FrozenDisk {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(storage) = &self.storage {
            for path in [self.path.clone(), self.top_path()] {
                if let Ok(relative) = storage.relative_path(&path) {
                    let _ = storage.remove_tree(relative);
                }
            }
            return;
        }
        let _ = fs::remove_file(&self.path);
        // The `.top` name only exists to give the live layer a stable place; the layer's
        // data stays reachable through the next view's link or the machine itself.
        let _ = fs::remove_file(self.top_path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_survives_its_source_name_and_keeps_its_predecessor_until_dropped() {
        let dir = std::env::temp_dir().join(format!("nestlet-frozen-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let layer = dir.join("layer.qcow2");
        fs::write(&layer, b"data").unwrap();
        let first = FrozenDisk::link(&dir, &layer, None).unwrap();
        let second = FrozenDisk::link(&dir, &layer, Some(first.clone())).unwrap();
        fs::remove_file(&layer).unwrap();
        assert_eq!(fs::read(second.path()).unwrap(), b"data");
        let (first_path, second_path) = (first.path().to_owned(), second.path().to_owned());
        drop(first);
        assert!(
            first_path.exists(),
            "the successor still needs its predecessor's name"
        );
        drop(second);
        assert!(!first_path.exists() && !second_path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
