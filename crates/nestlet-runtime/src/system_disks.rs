//! A local store of immutable system disk generations and paired stage manifests.
//!
//! Layout under the store root: `disks/<id>.qcow2` (read-only), `disks/<id>.json` (written
//! last, so a manifest means the disk is published) and `stages/<name>.<generation>.json`.
//! A generation is a qcow2 whose backing file is its parent's path in the same store.
//! Identifiers are digests of nothing: they are caller-chosen names, and integrity comes
//! from the SHA-256 in each manifest, checked along the whole chain on every open.
//!
//! Hosts may share one store. Every change to it happens under `.disks.lock`, files are published
//! with `hard_link` (which never overwrites) and what a host stages lives in its own
//! [`StagingArea`], so one host never touches another's work in progress.
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

use nestlet_vmm::Backend;
use rustix::fs::FlockOperation;

use crate::flock::{Locked, try_lock};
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

/// The private directory of this host's runtime session (`NESTLET_RUNTIME_SESSION`): an absolute
/// path the supervisor created for this host alone and removes when the host is gone. `None`
/// for a host started without one, which then keeps its transient files in the store root.
pub(crate) fn runtime_session() -> io::Result<Option<PathBuf>> {
    session_from(std::env::var_os("NESTLET_RUNTIME_SESSION"))
}

pub(crate) fn session_from(value: Option<OsString>) -> io::Result<Option<PathBuf>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let path = PathBuf::from(value);
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NESTLET_RUNTIME_SESSION must be an absolute path without `..`",
        ));
    }
    let path = fs::canonicalize(&path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("NESTLET_RUNTIME_SESSION {}: {error}", path.display()),
        )
    })?;
    if !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NESTLET_RUNTIME_SESSION must be a directory",
        ));
    }
    Ok(Some(path))
}

pub(crate) fn random_hex(bytes: usize) -> io::Result<String> {
    let mut buffer = vec![0u8; bytes];
    File::open("/dev/urandom")?.read_exact(&mut buffer)?;
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn missing_ok(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Remove a tree of this user's own, including directories copied without write permission.
fn remove_own_tree(dir: &Path) -> io::Result<()> {
    fn unlock(dir: &Path) -> io::Result<()> {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                unlock(&entry.path())?;
            }
        }
        Ok(())
    }
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            unlock(dir)?;
            fs::remove_dir_all(dir)
        }
        result => result,
    }
}

/// A directory only this process stages files in, on the file system of its parent so that a
/// staged file can be moved or linked into the store. `<parent>/<id>.lock` is held exclusively
/// for as long as the area lives; the kernel drops it when the process dies. Opening an area
/// removes the areas of processes that are gone and nothing else, so a host never sweeps what
/// another host is still using.
#[derive(Debug)]
pub(crate) struct StagingArea {
    dir: PathBuf,
    lock: PathBuf,
    next: AtomicU64,
    _live: Locked,
}

impl StagingArea {
    pub(crate) fn open(parent: &Path) -> io::Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        for entry in fs::read_dir(parent)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".lock") else {
                continue;
            };
            let Ok(file) = File::open(parent.join(&name)) else {
                continue;
            };
            // Only a lock nobody holds belongs to a process that is gone. Hold it until the lock
            // file is unlinked: a new session that locks the same file in between would otherwise
            // create its directory and see it removed.
            if let Ok(Some(_held)) = try_lock(file) {
                missing_ok(remove_own_tree(&parent.join(id)))?;
                // Its owner or another sweeper may have unlinked it after it was opened here.
                missing_ok(fs::remove_file(parent.join(&name)))?;
            }
        }
        loop {
            let id = random_hex(8)?;
            let lock = parent.join(format!("{id}.lock"));
            let file = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&lock)
            {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            let file = Locked::new(file, FlockOperation::LockExclusive)?;
            // A sweeper that opened the file before it was locked may have unlinked it.
            if fs::metadata(&lock).map(|meta| meta.ino()).ok()
                != Some(file.file().metadata()?.ino())
            {
                continue;
            }
            let dir = parent.join(&id);
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
            return Ok(Self {
                dir,
                lock,
                next: AtomicU64::new(0),
                _live: file,
            });
        }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Remove the area and all it holds. Nothing can be staged afterwards.
    pub(crate) fn remove(&self) -> io::Result<()> {
        // The lock file goes last: it is what a later sweep finds the area by.
        missing_ok(remove_own_tree(&self.dir))?;
        missing_ok(fs::remove_file(&self.lock))
    }

    /// A path in the area no other call has returned, not yet created.
    pub(crate) fn unique(&self, name: &str) -> PathBuf {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        self.dir.join(format!("{n}-{name}"))
    }
}

impl Drop for StagingArea {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

/// A host's directory for what it keeps only while it runs and that can be large: run files and
/// overlays of its machines, captured views, snapshots and the work of builds. It lives under
/// `<store>/hosts/<id>`, on the store's file system, so a sealed overlay moves into the store
/// without a copy and nothing lands in a temporary directory that may be memory.
///
/// A machine's QEMU can outlive the server and the supervisor, and nothing guarantees it keeps
/// a lock descriptor open, so the directory fails closed: it is removed only when it is
/// *proven* that nothing of the host remains. `<id>/.owner` (in the store, where a cleaner of
/// temporary directories cannot reach it) records who owns it:
/// - `session <dir>/lock`, `boot <boot id>`, `pgid <n>`, `sid <n>`: a supervised host. The
///   server is the leader of its own process group and session, and its children (QEMU)
///   inherit them. The host is gone when the boot differs (the machine restarted), or when
///   nobody holds `<dir>/lock`, `/proc` was read completely and no live process is in that
///   process group or session. A missing session directory or lock proves nothing. A reused
///   id can only keep the directory, never lose data. Nothing is ever signalled.
///   The supervisor, once it confirmed its group ended and dropped its own lock, calls
///   [`reclaim_scratch`]; the next host to open the store does the same as a fallback.
/// - `process`: a host started by hand. Nothing tells whether a QEMU of it (a machine, a build
///   or commit VM, one whose cleanup failed) is gone, and an empty registry proves nothing, so
///   it is never deleted wholesale: on exit only empty directories and the `.owner` of a
///   directory left with nothing else are removed. Whatever holds a file stays.
#[derive(Debug)]
pub(crate) struct HostScratch {
    dir: PathBuf,
    private: bool,
}

/// The identity of a supervised host's processes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Group {
    boot: String,
    pgid: u32,
    sid: u32,
}

fn boot_id() -> io::Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned())
}

/// `(state, pgrp, session)` from the text of `/proc/<pid>/stat`.
fn stat_fields(stat: &str) -> Option<(char, u32, u32)> {
    // The command name may hold spaces and parentheses; the fields follow its last `)`.
    let rest = stat.get(stat.rfind(')')? + 1..)?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let _ppid = fields.next()?;
    Some((
        state,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ))
}

impl Group {
    /// The group of this process.
    pub(crate) fn current() -> io::Result<Self> {
        let stat = fs::read_to_string("/proc/self/stat")?;
        let (_, pgid, sid) = stat_fields(&stat)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable /proc stat"))?;
        Ok(Self {
            boot: boot_id()?,
            pgid,
            sid,
        })
    }

    /// Whether the group may still have a live process. Answers `true` whenever that cannot
    /// be established.
    fn may_be_alive(&self, ignoring: Option<u32>) -> bool {
        match boot_id() {
            Ok(boot) if boot != self.boot => return false,
            Ok(_) => {}
            Err(_) => return true,
        }
        let Ok(entries) = fs::read_dir("/proc") else {
            return true;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return true;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.bytes().all(|byte| byte.is_ascii_digit())
                || ignoring.is_some_and(|pid| name == pid.to_string())
            {
                continue;
            }
            match fs::read_to_string(entry.path().join("stat")) {
                Ok(stat) => match stat_fields(&stat) {
                    // A zombie holds no file and cannot write one.
                    Some(('Z' | 'X', ..)) => {}
                    Some((_, pgid, sid)) if pgid == self.pgid || sid == self.sid => return true,
                    Some(_) => {}
                    None => return true,
                },
                // Ended since the directory was read.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return true,
            }
        }
        false
    }

    fn record(&self) -> String {
        format!("boot {}\npgid {}\nsid {}\n", self.boot, self.pgid, self.sid)
    }

    fn parse(text: &str) -> Option<Self> {
        let value = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix(' '))
        };
        Some(Self {
            boot: value("boot")?.to_owned(),
            pgid: value("pgid")?.parse().ok()?,
            sid: value("sid")?.parse().ok()?,
        })
    }
}

/// What `.owner` says of a supervised host: its lock and group.
struct SessionOwner {
    lock: PathBuf,
    group: Group,
}

fn session_owner(dir: &Path) -> Option<SessionOwner> {
    let text = fs::read_to_string(dir.join(".owner")).ok()?;
    let lock = text.lines().next()?.strip_prefix("session ")?;
    Some(SessionOwner {
        lock: PathBuf::from(lock),
        group: Group::parse(&text)?,
    })
}

/// Whether the host of `owner` is proven gone. Only the lock being free, or the group being
/// empty, is never enough alone. `ignoring` is a process that does not count: the supervisor
/// reclaiming its own group.
fn host_gone(owner: &SessionOwner, ignoring: Option<u32>) -> bool {
    let lock_free = match File::open(&owner.lock) {
        Ok(file) => matches!(try_lock(file), Ok(Some(_))),
        // A cleaned temporary directory proves nothing, the group check decides.
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    };
    lock_free && !owner.group.may_be_alive(ignoring)
}

/// Serializes the removals of host directories across processes, so two sweepers (or a
/// supervisor and a sweeper) never act on the same directory at once.
fn sweep_guard(hosts: &Path) -> io::Result<Locked> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(hosts.join(".sweep.lock"))?;
    Ok(Locked::new(file, FlockOperation::LockExclusive)?)
}

fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl HostScratch {
    #[cfg(target_os = "linux")]
    pub(crate) fn open_volatile(store_root: &Path) -> io::Result<Self> {
        let parent = store_root.join("hosts");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&parent)?;
        loop {
            let dir = parent.join(random_hex(8)?);
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Self { dir, private: true }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// Make this host's directory under `store_root` and remove those of supervised hosts
    /// that are proven gone. `session` is the runtime session directory, when there is one;
    /// its `lock` must exist and be held by this host's group.
    pub(crate) fn open(store_root: &Path, session: Option<&Path>) -> io::Result<Self> {
        let group = session.map(|_| Group::current()).transpose()?;
        Self::open_as(store_root, session, group)
    }

    fn open_as(
        store_root: &Path,
        session: Option<&Path>,
        group: Option<Group>,
    ) -> io::Result<Self> {
        let parent = store_root.join("hosts");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&parent)?;
        {
            let _guard = sweep_guard(&parent)?;
            for entry in fs::read_dir(&parent)? {
                let path = entry?.path();
                // Kill what a dead host left running first: a live machine would otherwise
                // keep its host from being proven gone.
                nestlet_vmm::orphans::reap_dead_hosts(&path.join("run"))?;
                if session_owner(&path).is_some_and(|owner| host_gone(&owner, None)) {
                    remove_tree(&path)?;
                }
            }
        }
        let owner = match (session, &group) {
            (Some(session), Some(group)) => {
                let lock = session.join("lock");
                File::open(&lock).map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("the runtime session has no {}: {error}", lock.display()),
                    )
                })?;
                format!("session {}\n{}", lock.display(), group.record())
            }
            _ => "process".to_owned(),
        };
        let dir = loop {
            let dir = parent.join(random_hex(8)?);
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => break dir,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        };
        let made = (|| {
            write_new(&dir.join(".owner"), owner.as_bytes())?;
            if let Some(session) = session {
                // Where the supervisor finds what to reclaim once the group has ended.
                let staged = session.join("scratch.tmp");
                fs::write(&staged, dir.as_os_str().as_encoded_bytes())?;
                fs::rename(staged, session.join("scratch"))?;
            }
            Ok(())
        })();
        if let Err(error) = made {
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }
        Ok(Self {
            dir,
            private: session.is_none(),
        })
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether this host alone decides when the directory goes.
    pub(crate) fn is_private(&self) -> bool {
        self.private
    }

    /// Remove what is certainly unused: empty directories, and the directory itself once
    /// nothing but its `.owner` is left. A file, even a stale one, is kept.
    pub(crate) fn release_unused(&self) {
        fn prune(dir: &Path, top: bool) -> bool {
            let mut kept = false;
            let Ok(entries) = fs::read_dir(dir) else {
                return true;
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    return true;
                };
                let path = entry.path();
                let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                if top && entry.file_name() == ".owner" {
                    continue;
                }
                kept |= !is_dir || prune(&path, false);
            }
            if !kept && !top {
                kept = fs::remove_dir(dir).is_err();
            }
            kept
        }
        if !prune(&self.dir, true) {
            let _ = fs::remove_file(self.dir.join(".owner"));
            let _ = fs::remove_dir(&self.dir);
        }
    }
}

/// Remove the scratch directory of the host that ran under `session`, for a supervisor that
/// confirmed its process group ended and released its own hold on the session's `lock`.
/// Returns `false`, touching nothing, while anything holds that lock or a process of the
/// recorded group may be alive: the directory is the host's own record, read from the store,
/// so a vanished session proves nothing. Refuses a recorded directory that is not one of
/// this store's host directories made for this session.
pub(crate) fn reclaim_scratch(store_root: &Path, session: &Path) -> io::Result<bool> {
    // The supervisor that calls this is itself in the group it supervised, and only it.
    reclaim_scratch_ignoring(store_root, session, std::process::id())
}

fn reclaim_scratch_ignoring(store_root: &Path, session: &Path, caller: u32) -> io::Result<bool> {
    let session = fs::canonicalize(session)?;
    let lock = session.join("lock");
    let recorded = match fs::read(session.join("scratch")) {
        Ok(bytes) => PathBuf::from(std::ffi::OsStr::from_bytes(&bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    let hosts = match fs::canonicalize(store_root.join("hosts")) {
        Ok(hosts) => hosts,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    let _guard = sweep_guard(&hosts)?;
    let dir = match fs::canonicalize(&recorded) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    let owner = session_owner(&dir).filter(|owner| owner.lock == lock);
    let Some(owner) = owner.filter(|_| dir.parent() == Some(hosts.as_path())) else {
        return Err(invalid(format!(
            "{} is not the scratch directory of this session",
            recorded.display()
        )));
    };
    if !host_gone(&owner, Some(caller)) {
        return Ok(false);
    }
    remove_tree(&dir)?;
    Ok(true)
}

impl SystemDiskStore {
    /// See [`reclaim_scratch`]: for the supervisor of a host to call once its process group
    /// has ended and it released its own lock.
    pub fn reclaim_host_scratch(store_root: &Path, session: &Path) -> io::Result<bool> {
        reclaim_scratch(store_root, session)
    }
}

/// Whether `file` is still what `path` names.
pub(crate) fn is_current(file: &File, path: &Path) -> io::Result<bool> {
    let (open, named) = (file.metadata()?, fs::metadata(path));
    match named {
        Ok(named) => Ok((open.dev(), open.ino()) == (named.dev(), named.ino())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
type DiskImportCommit<'a> =
    dyn FnMut(&mut dyn FnMut() -> io::Result<DiskManifest>) -> Result<Vec<u8>, tonic::Status> + 'a;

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
    _pin: Locked,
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
    staging: StagingArea,
    #[cfg(target_os = "linux")]
    storage: Option<Arc<crate::RuntimeStorage>>,
    /// Who sealed which disk; see [`SystemDiskStore::visible_to`].
    owners: Arc<crate::state::Database>,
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
pub(crate) fn backing_of(path: &Path) -> io::Result<Option<PathBuf>> {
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

/// A new private file holding `bytes`.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn exists(id: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("disk {id} already exists"),
    )
}

impl SystemDiskStore {
    /// Open or create a store at `root` (owner-only directories).
    pub fn open(root: &Path) -> io::Result<Self> {
        Self::open_with_database(root, |root| {
            crate::state::Database::open(root).map(Arc::new)
        })
    }

    pub(crate) fn open_with_database(
        root: &Path,
        open_database: impl FnOnce(&Path) -> io::Result<Arc<crate::state::Database>>,
    ) -> io::Result<Self> {
        Self::open_at(root, open_database, true)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn open_volatile(storage: &Arc<crate::RuntimeStorage>) -> io::Result<Self> {
        let store = storage.session().join("store");
        storage.create_dir_all(&store)?;
        let root = storage.logical_path(&store)?;
        let mut store = Self::open_at(&root, |_| Ok(storage.database()), false)?;
        store.storage = Some(storage.clone());
        Ok(store)
    }

    fn open_at(
        root: &Path,
        open_database: impl FnOnce(&Path) -> io::Result<Arc<crate::state::Database>>,
        canonicalize: bool,
    ) -> io::Result<Self> {
        for sub in ["disks", "stages"] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(root.join(sub))?;
        }
        let root = if canonicalize {
            fs::canonicalize(root)?
        } else {
            root.to_owned()
        };
        Ok(Self {
            staging: StagingArea::open(&root.join("staging"))?,
            owners: open_database(&root)?,
            #[cfg(target_os = "linux")]
            storage: None,
            root,
        })
    }

    /// Record that the user `owner` sealed disk `id`.
    pub(crate) fn set_owner(&self, id: &str, owner: u32) -> io::Result<()> {
        self.owners.set_disk_owner(id, owner)
    }

    /// Whether `user` may see disk `id`: one a user sealed is that user's alone, and one without
    /// an owner (the operator's base disks) is everyone's. Another user's disk is as unknown as
    /// a disk that does not exist.
    pub(crate) fn visible_to(&self, id: &str, user: u32) -> io::Result<()> {
        let owner = self.owners.disk_owner(id)?;
        match owner {
            Some(owner) if owner != user => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no disk {id}"),
            )),
            _ => Ok(()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn database(&self) -> Arc<crate::state::Database> {
        self.owners.clone()
    }

    /// Serializes every change to the store across threads and processes.
    fn guard(&self) -> io::Result<Locked> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join(".disks.lock"))?;
        Ok(Locked::new(file, FlockOperation::LockExclusive)?)
    }

    fn disk_path(&self, id: &str) -> PathBuf {
        self.root.join("disks").join(format!("{id}.qcow2"))
    }

    fn matches_backing(&self, backing: &Path, parent: &str) -> io::Result<bool> {
        #[cfg(target_os = "linux")]
        if let Some(storage) = &self.storage {
            let expected = self.disk_path(parent);
            let relative = storage.relative_path(&expected)?;
            let alias = PathBuf::from(format!(
                "/proc/self/fd/{}",
                crate::RuntimeStorage::CHILD_ROOT_FD
            ));
            if backing != alias.join(relative) {
                return Ok(false);
            }
            return storage
                .open_file(relative, crate::StorageFileMode::Read)
                .and_then(|file| file.metadata())
                .map(|metadata| metadata.is_file());
        }
        Ok(fs::canonicalize(backing)? == self.disk_path(parent))
    }

    fn manifest_path(&self, id: &str) -> PathBuf {
        self.root.join("disks").join(format!("{id}.json"))
    }

    /// Where a finished overlay is staged before it is verified and published: a path of this
    /// host's own staging area, on the store's file system, never shared with another host.
    pub(crate) fn staging_path(&self, id: &str) -> PathBuf {
        self.staging.unique(id)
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

    /// Register an existing standalone qcow2 as the base of a lineage. The file is copied.
    pub fn import_base(&self, id: &str, role: &str, source: &Path) -> io::Result<DiskManifest> {
        valid_name(id)?;
        valid_name(role)?;
        if self.manifest_path(id).exists() {
            return Err(exists(id));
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

    #[cfg(target_os = "linux")]
    #[allow(clippy::result_large_err)]
    pub(crate) fn import_embedded(
        &self,
        source: File,
        id: &str,
        role: &str,
        backend: &dyn Backend,
        cancelled: &dyn Fn() -> bool,
        commit: &mut DiskImportCommit<'_>,
    ) -> Result<Vec<u8>, tonic::Status> {
        use std::os::unix::fs::FileExt;
        use tonic::Status;

        valid_name(id).map_err(|e| Status::invalid_argument(e.to_string()))?;
        valid_name(role).map_err(|e| Status::invalid_argument(e.to_string()))?;
        if self.manifest_path(id).exists() {
            return Err(Status::already_exists(format!("disk {id} already exists")));
        }
        let metadata = source
            .metadata()
            .map_err(|e| Status::invalid_argument(e.to_string()))?;
        if !metadata.is_file() {
            return Err(Status::invalid_argument("source must be a regular file"));
        }
        let staging = self.staging_path(id);
        let storage_error = |e: io::Error| {
            if e.kind() == io::ErrorKind::StorageFull || e.raw_os_error() == Some(libc::EDQUOT) {
                Status::resource_exhausted(e.to_string())
            } else {
                Status::internal(e.to_string())
            }
        };
        let result = (|| {
            let mut to = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staging)
                .map_err(storage_error)?;
            let mut buffer = vec![0u8; 1024 * 1024];
            let mut offset = 0u64;
            loop {
                if cancelled() {
                    return Err(Status::cancelled("call cancelled"));
                }
                let n = source
                    .read_at(&mut buffer, offset)
                    .map_err(|e| Status::invalid_argument(e.to_string()))?;
                if n == 0 {
                    break;
                }
                to.write_all(&buffer[..n]).map_err(storage_error)?;
                offset += n as u64;
            }
            drop(to);
            let mut header = [0u8; 20];
            File::open(&staging)
                .and_then(|f| f.read_exact_at(&mut header, 0))
                .map_err(|e| Status::invalid_argument(e.to_string()))?;
            if &header[..4] != b"QFI\xfb" || header[8..20].iter().any(|byte| *byte != 0) {
                return Err(Status::invalid_argument("a base must be standalone qcow2"));
            }
            if cancelled() {
                return Err(Status::cancelled("call cancelled"));
            }
            backend
                .verify_system_disk(&staging, &self.root, Duration::from_secs(120))
                .map_err(|e| Status::invalid_argument(format!("{}: {}", e.stage, e.source)))?;
            if cancelled() {
                return Err(Status::cancelled("call cancelled"));
            }
            commit(&mut || self.finish(&staging, id, None, role))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&staging);
        }
        result
    }

    /// Hash `staging`, make it read-only, move it into place and publish its manifest.
    ///
    /// The disk and then its manifest are linked under the store lock, so another host sees
    /// both or neither, an id is claimed by exactly one publisher and the parent cannot be
    /// removed in between.
    fn finish(
        &self,
        staging: &Path,
        id: &str,
        parent: Option<&str>,
        role: &str,
    ) -> io::Result<DiskManifest> {
        let (sha256, bytes) = hash_file(staging)?;
        fs::set_permissions(staging, fs::Permissions::from_mode(0o444))?;
        let manifest = DiskManifest {
            id: id.to_owned(),
            parent: parent.map(str::to_owned),
            role: role.to_owned(),
            sha256,
            bytes,
        };
        let staged_manifest = self.staging.unique(&format!("{id}.json"));
        let published = (|| {
            write_new(
                &staged_manifest,
                &serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?,
            )?;
            let _guard = self.guard()?;
            if let Some(parent) = parent {
                self.manifest(parent)?;
            }
            if self.manifest_path(id).exists() {
                return Err(exists(id));
            }
            // A disk without a manifest is what a publisher that died between the two links
            // left; a live one holds the lock, and nothing can lease a disk without manifest.
            match fs::remove_file(self.disk_path(id)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            // hard_link fails if the target exists, so nothing is ever overwritten.
            fs::hard_link(staging, self.disk_path(id))?;
            fs::hard_link(&staged_manifest, self.manifest_path(id)).inspect_err(|_| {
                let _ = fs::remove_file(self.disk_path(id));
            })
        })();
        let _ = fs::remove_file(&staged_manifest);
        published?;
        let _ = fs::remove_file(staging);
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
        if self.manifest_path(id).exists() {
            return Err(exists(id));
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
            if !self.matches_backing(&backing, parent)? {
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
                    if !self.matches_backing(&backing, parent)? {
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
        let file = Locked::new(file, FlockOperation::NonBlockingLockShared).map_err(|error| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("disk {id} is being removed: {error}"),
            )
        })?;
        // A removal that finished after `verify` leaves this lock on a file nobody can name.
        if !is_current(file.file(), &path)? {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("disk {id} was removed"),
            ));
        }
        Ok(DiskLease { path, _pin: file })
    }

    /// Remove a generation nobody depends on: no descendant, no stage, no live lease.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        let _guard = self.guard()?;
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
        let _lock = Locked::new(file, FlockOperation::NonBlockingLockExclusive).map_err(|_| {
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
        // Verifying hashes whole disks, so it happens before the lock is taken; what could
        // change meanwhile is checked again under it.
        let _guard = self.guard()?;
        for id in disks.values() {
            self.manifest(id)?;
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
            let tmp = self.staging.unique(&format!("{name}.{generation}.json"));
            write_new(
                &tmp,
                &serde_json::to_vec_pretty(&stage).map_err(io::Error::other)?,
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
