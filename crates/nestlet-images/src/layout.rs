//! Opens the parts of a layout one name at a time, so that none of them can be a link.
#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

#[cfg(unix)]
mod unix {
    use rustix::fs::{CWD, Dir, Mode, OFlags, openat};
    use std::{fs::File, io, path::Path};

    /// An open directory of a layout.
    pub type LayoutDir = File;

    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    pub fn open(path: &Path) -> io::Result<LayoutDir> {
        Ok(openat(CWD, path, DIRECTORY, Mode::empty())?.into())
    }

    pub fn open_dir(parent: &LayoutDir, name: &str) -> io::Result<LayoutDir> {
        Ok(openat(parent, name, DIRECTORY, Mode::empty())?.into())
    }

    const ANY_FILE: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);

    pub fn open_file(parent: &LayoutDir, name: &str) -> io::Result<File> {
        Ok(openat(parent, name, ANY_FILE, Mode::empty())?.into())
    }

    /// Open the file `path`, which may not be a link itself.
    pub fn open_unlinked(path: &Path) -> io::Result<File> {
        Ok(openat(CWD, path, ANY_FILE, Mode::empty())?.into())
    }

    /// The names in `dir`, listed through the open directory and not through its path.
    pub fn names(dir: &LayoutDir) -> io::Result<impl Iterator<Item = io::Result<Vec<u8>>>> {
        Ok(Dir::read_from(dir)?
            .map(|entry| Ok(entry?.file_name().to_bytes().to_vec()))
            .filter(|name| !matches!(name.as_deref(), Ok(b"." | b".."))))
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        fs::{self, File, OpenOptions},
        io,
        os::windows::fs::OpenOptionsExt,
        path::{Path, PathBuf},
    };

    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    /// An open directory of a layout. Nobody can rename or replace it, or a directory above it,
    /// while its handle is open, so its path keeps naming it.
    pub struct LayoutDir {
        path: PathBuf,
        _handle: File,
    }

    /// Open `path` itself, a directory too, and refuse a link.
    fn open_with(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
        let file = options
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        if file.metadata()?.is_symlink() {
            return Err(io::Error::other("is a link"));
        }
        Ok(file)
    }

    pub fn open(path: &Path) -> io::Result<LayoutDir> {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let handle = open_with(path, OpenOptions::new().share_mode(share))?;
        if !handle.metadata()?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(LayoutDir {
            path: path.to_owned(),
            _handle: handle,
        })
    }

    pub fn open_dir(parent: &LayoutDir, name: &str) -> io::Result<LayoutDir> {
        open(&parent.path.join(name))
    }

    pub fn open_file(parent: &LayoutDir, name: &str) -> io::Result<File> {
        open_with(&parent.path.join(name), &mut OpenOptions::new())
    }

    /// Open the file `path`, which may not be a link itself.
    pub fn open_unlinked(path: &Path) -> io::Result<File> {
        open_with(path, &mut OpenOptions::new())
    }

    pub fn names(dir: &LayoutDir) -> io::Result<impl Iterator<Item = io::Result<Vec<u8>>>> {
        Ok(fs::read_dir(&dir.path)?.map(|entry| Ok(entry?.file_name().into_encoded_bytes())))
    }

    #[test]
    fn an_open_directory_cannot_be_replaced_through_any_part_of_its_path() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = temp.path().join("blobs");
        fs::create_dir_all(blobs.join("sha256")).unwrap();
        let open = open(&blobs.join("sha256")).unwrap();
        for path in [&blobs, &blobs.join("sha256")] {
            assert!(fs::rename(path, temp.path().join("moved")).is_err());
        }
        drop(open);
        fs::rename(&blobs, temp.path().join("moved")).unwrap();
    }
}
