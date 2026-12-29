use super::{OciError, io_error, malformed};
use rustix::fs::{self, AtFlags, Dir, FileType, Gid, Mode, OFlags, ResolveFlags, Uid, XattrFlags};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::{OsStr, OsString},
    fs::File,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

/// A `security.capability` value, the kernel's `vfs_cap_data`: revision 2, or
/// revision 3 with the uid of the user namespace root it applies to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Capability {
    bytes: [u8; 24],
    len: usize,
}
impl Capability {
    pub fn parse(value: &[u8]) -> Option<Self> {
        let magic = u32::from_le_bytes(value.get(..4)?.try_into().ok()?);
        // Bit 0 is the effective flag, the only one the kernel accepts.
        let len = match magic & !1 {
            0x0200_0000 => 20,
            0x0300_0000 => 24,
            _ => return None,
        };
        // -1 is no uid: the kernel refuses such a root id.
        if value.len() != len || (len == 24 && value[20..] == [0xff; 4]) {
            return None;
        }
        let mut bytes = [0; 24];
        bytes[..len].copy_from_slice(value);
        Some(Self { bytes, len })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Attributes {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub capability: Option<Capability>,
}
pub(super) enum Action {
    Dir(PathBuf, Attributes),
    File(PathBuf, PathBuf, Attributes),
    Symlink(PathBuf, PathBuf, Attributes),
    Hardlink(PathBuf, PathBuf, Attributes),
    Delete(PathBuf),
    Opaque(PathBuf),
}

fn forget<T>(map: &mut BTreeMap<PathBuf, T>, p: &Path, include_self: bool) {
    use std::ops::Bound::{Excluded, Included, Unbounded};
    let start = if include_self {
        Included(p)
    } else {
        Excluded(p)
    };
    let keys: Vec<_> = map
        .range::<Path, _>((start, Unbounded))
        .take_while(|(key, _)| key.starts_with(p))
        .map(|(key, _)| key.clone())
        .collect();
    for key in keys {
        map.remove(&key);
    }
}
fn absent(e: rustix::io::Errno) -> bool {
    e == rustix::io::Errno::NOENT || e == rustix::io::Errno::NOTDIR
}
fn verify_directory(fd: impl std::os::fd::AsFd, a: Attributes) -> Result<(), OciError> {
    let stat = fs::fstat(fd).map_err(|e| io_error("directory attributes", e))?;
    if stat.st_mode & 0o7777 != a.mode || stat.st_uid != a.uid || stat.st_gid != a.gid {
        return Err(malformed(
            "directory attributes",
            "ownership or mode was not preserved",
        ));
    }
    Ok(())
}
const MAX_DEPTH: u64 = 256;

fn check_depth(path: &Path) -> Result<(), OciError> {
    if path.components().count() > MAX_DEPTH as usize {
        return Err(OciError::Limit {
            context: "materialized path depth".into(),
            limit: MAX_DEPTH,
        });
    }
    Ok(())
}

fn open_dir(root: &File, path: &Path) -> rustix::io::Result<File> {
    let mut dir = File::from(fs::openat2(
        root,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
    )?);
    for component in path.components() {
        dir = File::from(fs::openat2(
            &dir,
            component.as_os_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )?);
    }
    Ok(dir)
}
fn remove_at(parent: &File, name: &OsStr) -> rustix::io::Result<()> {
    let stat = match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(s) => s,
        Err(e) if absent(e) => return Ok(()),
        Err(e) => return Err(e),
    };
    if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
        let dir = File::from(fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        clear_dir(&dir)?;
        fs::unlinkat(parent, name, AtFlags::REMOVEDIR)
    } else {
        fs::unlinkat(parent, name, AtFlags::empty())
    }
}
fn clear_dir(dir: &File) -> rustix::io::Result<()> {
    let mut entries = Dir::read_from(dir)?;
    while let Some(entry) = entries.read() {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name != b"." && name != b".." {
            remove_at(dir, OsStr::from_bytes(name))?;
        }
    }
    Ok(())
}

pub(super) struct Sink {
    root: File,
    spool: File,
    attrs: BTreeMap<PathBuf, (Attributes, bool)>,
    links: BTreeMap<PathBuf, PathBuf>,
}
impl Sink {
    pub fn new(path: &Path, spool: &Path) -> Result<Self, OciError> {
        let root = fs::open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|e| io_error("open staging root", e))?;
        let spool = fs::open(
            spool,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|e| io_error("open spool", e))?;
        Ok(Self {
            root,
            spool,
            attrs: BTreeMap::new(),
            links: BTreeMap::new(),
        })
    }
    fn resolve(&self, base: &Path, path: &Path) -> Result<PathBuf, OciError> {
        let mut todo = VecDeque::new();
        for c in path.components() {
            match c {
                Component::Normal(n) => todo.push_back(n.to_owned()),
                Component::CurDir => (),
                Component::ParentDir => todo.push_back(OsString::from("..")),
                _ => return Err(malformed("link", "absolute target")),
            }
        }
        let mut out = base.to_path_buf();
        let mut followed = 0;
        while let Some(part) = todo.pop_front() {
            if part == ".." {
                if !out.pop() {
                    return Err(malformed("link", "target escapes root"));
                }
                continue;
            }
            out.push(&part);
            if let Some(target) = self.links.get(&out) {
                followed += 1;
                if followed > 40 {
                    return Err(malformed("link", "too many symlinks or cycle"));
                }
                out.pop();
                let mut components = Vec::new();
                for c in target.components() {
                    match c {
                        Component::Normal(n) => components.push(n.to_owned()),
                        Component::CurDir => (),
                        Component::ParentDir => components.push(OsString::from("..")),
                        _ => return Err(malformed("link", "absolute target")),
                    }
                }
                for part in components.into_iter().rev() {
                    todo.push_front(part);
                }
            }
        }
        check_depth(&out)?;
        Ok(out)
    }
    fn destination(&self, p: &Path) -> Result<PathBuf, OciError> {
        if p.as_os_str().is_empty() {
            return Ok(PathBuf::new());
        }
        let mut parent = self.resolve(Path::new(""), p.parent().unwrap())?;
        parent.push(p.file_name().unwrap());
        check_depth(&parent)?;
        Ok(parent)
    }
    fn parents(&self, p: &Path) -> Result<(), OciError> {
        let mut dir =
            open_dir(&self.root, Path::new("")).map_err(|e| io_error("open parent", e))?;
        if let Some(parent) = p.parent() {
            for c in parent.components() {
                let name = c.as_os_str();
                match fs::mkdirat(&dir, name, Mode::from_bits_truncate(0o755)) {
                    Ok(()) => {
                        let child = fs::openat(
                            &dir,
                            name,
                            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                            Mode::empty(),
                        )
                        .map_err(|e| io_error("open new parent", e))?;
                        fs::fchmod(&child, Mode::from_bits_truncate(0o755))
                            .map_err(|e| io_error("parent mode", e))?;
                    }
                    Err(e) if e == rustix::io::Errno::EXIST => (),
                    Err(e) => return Err(io_error("create parent", e)),
                }
                dir = open_dir(&dir, Path::new(name)).map_err(|e| io_error("open parent", e))?;
            }
        }
        Ok(())
    }
    fn forget(&mut self, p: &Path, include: bool) {
        forget(&mut self.attrs, p, include);
        forget(&mut self.links, p, include);
    }
    fn delete(&mut self, p: &Path) -> Result<(), OciError> {
        let p = self.destination(p)?;
        let parent = match open_dir(&self.root, p.parent().unwrap()) {
            Ok(d) => d,
            Err(e) if absent(e) => {
                self.forget(&p, true);
                return Ok(());
            }
            Err(e) => return Err(io_error("whiteout parent", e)),
        };
        remove_at(&parent, p.file_name().unwrap()).map_err(|e| io_error("remove entry", e))?;
        self.forget(&p, true);
        Ok(())
    }
    /// Remove a lower symlink that this layer replaces with a directory.
    ///
    /// Whiteouts and opaque markers run before the layer's own entries. Without
    /// this, `lib/.wh..wh..opq` would follow a lower `lib -> usr/lib` and empty
    /// the link's target instead of the directory that replaces the link.
    fn replace_linked_directory(&mut self, p: &Path) -> Result<(), OciError> {
        let p = self.destination(p)?;
        if !self.links.contains_key(&p) {
            return Ok(());
        }
        match open_dir(&self.root, p.parent().unwrap()) {
            Ok(parent) => remove_at(&parent, p.file_name().unwrap())
                .map_err(|e| io_error("replace linked directory", e))?,
            Err(e) if absent(e) => (),
            Err(e) => return Err(io_error("replace linked directory", e)),
        }
        self.forget(&p, true);
        Ok(())
    }
    pub fn apply(&mut self, actions: Vec<Action>) -> Result<(), OciError> {
        for action in &actions {
            if let Action::Dir(p, _) = action {
                self.replace_linked_directory(p)?;
            }
        }
        for action in &actions {
            match action {
                Action::Delete(p) => self.delete(p)?,
                Action::Opaque(p) => {
                    let p = self.resolve(Path::new(""), p)?;
                    match open_dir(&self.root, &p) {
                        Ok(dir) => clear_dir(&dir).map_err(|e| io_error("opaque directory", e))?,
                        Err(e) if absent(e) => (),
                        Err(e) => return Err(io_error("opaque directory", e)),
                    }
                    self.forget(&p, false);
                }
                _ => (),
            }
        }
        for action in actions {
            let (path, attrs) = match action {
                Action::Dir(p, a) => {
                    let p = self.destination(&p)?;
                    if p.as_os_str().is_empty() {
                        self.attrs.insert(p, (a, false));
                        continue;
                    }
                    self.parents(&p)?;
                    let dir = open_dir(&self.root, p.parent().unwrap())
                        .map_err(|e| io_error("directory parent", e))?;
                    let name = p.file_name().unwrap();
                    match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
                        Ok(s) if FileType::from_raw_mode(s.st_mode) == FileType::Directory => (),
                        Ok(_) => {
                            remove_at(&dir, name).map_err(|e| io_error("replace directory", e))?;
                            self.forget(&p, true);
                        }
                        Err(e) if e == rustix::io::Errno::NOENT => (),
                        Err(e) => return Err(io_error("directory metadata", e)),
                    }
                    match fs::mkdirat(&dir, name, Mode::from_bits_truncate(0o700)) {
                        Ok(()) => (),
                        Err(e) if e == rustix::io::Errno::EXIST => (),
                        Err(e) => return Err(io_error("directory", e)),
                    }
                    (p, (a, false))
                }
                Action::File(p, source, a) => {
                    let p = self.destination(&p)?;
                    self.parents(&p)?;
                    let dir = open_dir(&self.root, p.parent().unwrap())
                        .map_err(|e| io_error("file parent", e))?;
                    remove_at(&dir, p.file_name().unwrap())
                        .map_err(|e| io_error("replace file", e))?;
                    self.forget(&p, true);
                    fs::renameat(
                        &self.spool,
                        source.file_name().unwrap(),
                        &dir,
                        p.file_name().unwrap(),
                    )
                    .map_err(|e| io_error("install file", e))?;
                    (p, (a, false))
                }
                Action::Symlink(p, target, a) => {
                    let p = self.destination(&p)?;
                    self.parents(&p)?;
                    let target = if target.is_absolute() {
                        // The stored link is relative to the resolved, not archived, parent.
                        let mut relative = PathBuf::new();
                        for _ in p.parent().unwrap().components() {
                            relative.push("..");
                        }
                        relative.push(target.strip_prefix("/").unwrap());
                        if relative.as_os_str().is_empty() {
                            relative.push(".");
                        }
                        relative
                    } else {
                        target
                    };
                    self.resolve(p.parent().unwrap(), &target)?;
                    let dir = open_dir(&self.root, p.parent().unwrap())
                        .map_err(|e| io_error("symlink parent", e))?;
                    remove_at(&dir, p.file_name().unwrap())
                        .map_err(|e| io_error("replace symlink", e))?;
                    self.forget(&p, true);
                    fs::symlinkat(&target, &dir, p.file_name().unwrap())
                        .map_err(|e| io_error("create symlink", e))?;
                    self.links.insert(p.clone(), target);
                    (p, (a, true))
                }
                Action::Hardlink(p, target, a) => {
                    let p = self.destination(&p)?;
                    self.parents(&p)?;
                    let target = self.resolve(Path::new(""), &target)?;
                    if p == target {
                        return Err(malformed("hard link", "self link"));
                    }
                    let source_dir = open_dir(&self.root, target.parent().unwrap_or(Path::new("")))
                        .map_err(|e| io_error("hard link target parent", e))?;
                    let source_name = target
                        .file_name()
                        .ok_or_else(|| malformed("hard link", "empty target"))?;
                    let stat = fs::statat(&source_dir, source_name, AtFlags::SYMLINK_NOFOLLOW)
                        .map_err(|e| io_error("hard link target", e))?;
                    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                        return Err(malformed("hard link", "target is not a regular file"));
                    }
                    // A link entry may leave out the file capability of its target.
                    let capability = a
                        .capability
                        .or_else(|| self.attrs.get(&target).and_then(|(t, _)| t.capability));
                    let a = Attributes { capability, ..a };
                    if self.attrs.get(&target) != Some(&(a, false)) {
                        return Err(malformed("hard link", "target attributes disagree"));
                    }
                    let dir = open_dir(&self.root, p.parent().unwrap())
                        .map_err(|e| io_error("hard link parent", e))?;
                    remove_at(&dir, p.file_name().unwrap())
                        .map_err(|e| io_error("replace hard link", e))?;
                    self.forget(&p, true);
                    fs::linkat(
                        &source_dir,
                        source_name,
                        &dir,
                        p.file_name().unwrap(),
                        AtFlags::empty(),
                    )
                    .map_err(|e| io_error("create hard link", e))?;
                    (p, (a, false))
                }
                Action::Delete(_) | Action::Opaque(_) => continue,
            };
            self.attrs.insert(path, attrs);
        }
        Ok(())
    }
    pub fn finish(&self) -> Result<(), OciError> {
        for (p, target) in &self.links {
            self.resolve(p.parent().unwrap(), target)?;
        }
        if !self.attrs.contains_key(Path::new("")) {
            fs::fchmod(&self.root, Mode::from_bits_truncate(0o755))
                .map_err(|e| io_error("root mode", e))?;
        }
        let mut linked = std::collections::HashSet::new();
        for (p, (a, symlink)) in self.attrs.iter().rev() {
            if p.as_os_str().is_empty() {
                fs::fchown(
                    &self.root,
                    Some(Uid::from_raw(a.uid)),
                    Some(Gid::from_raw(a.gid)),
                )
                .map_err(|e| io_error("root ownership", e))?;
                fs::fchmod(&self.root, Mode::from_bits_truncate(a.mode))
                    .map_err(|e| io_error("root mode", e))?;
                verify_directory(&self.root, *a)?;
                continue;
            }
            let dir = open_dir(&self.root, p.parent().unwrap())
                .map_err(|e| io_error("attribute parent", e))?;
            let name = p.file_name().unwrap();
            if *symlink {
                fs::chownat(
                    &dir,
                    name,
                    Some(Uid::from_raw(a.uid)),
                    Some(Gid::from_raw(a.gid)),
                    AtFlags::SYMLINK_NOFOLLOW,
                )
                .map_err(|e| io_error("symlink ownership", e))?;
            } else {
                let stat = fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|e| io_error("attribute metadata", e))?;
                if stat.st_nlink > 1
                    && FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                    && !linked.insert((stat.st_dev, stat.st_ino))
                {
                    continue;
                }
                let fd = fs::openat(
                    &dir,
                    name,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| io_error("open attributes", e))?;
                fs::fchown(&fd, Some(Uid::from_raw(a.uid)), Some(Gid::from_raw(a.gid)))
                    .map_err(|e| io_error("preserve ownership", e))?;
                fs::fchmod(&fd, Mode::from_bits_truncate(a.mode))
                    .map_err(|e| io_error("preserve mode", e))?;
                // After the ownership change, which removes it.
                if let Some(capability) = &a.capability {
                    fs::fsetxattr(
                        &fd,
                        "security.capability",
                        &capability.bytes[..capability.len],
                        XattrFlags::empty(),
                    )
                    .map_err(|e| io_error(&format!("set file capability of {}", p.display()), e))?;
                }
                if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
                    verify_directory(&fd, *a)?;
                }
            }
        }
        Ok(())
    }
}
