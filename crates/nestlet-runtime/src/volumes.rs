//! Durable directory registrations. The host owns the registry and lock files, never the
//! contents of a registered directory. A shared lock pins a registration while it is in use.
use std::fs::{self, File, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::chown;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use nestlet_vmm::sys::{self, PrivateFile};
use rusqlite::{OptionalExtension, params};

use crate::flock::{Locked, try_lock};
use crate::host_grpc::reason::{self, ErrorReason};
#[cfg(target_os = "linux")]
use crate::state::process_start;
use crate::state::{Database, sql};
use crate::system_disks::{is_current, valid_name};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VolumeManifest {
    pub name: String,
    pub id: String,
    pub path: String,
}

fn stale(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("the handle of volume {name} is stale: it was removed and created again"),
    )
}

fn busy(name: &str) -> io::Error {
    reason::io_error(
        io::ErrorKind::ResourceBusy,
        ErrorReason::VolumeInUse,
        format!("volume in use: {name}"),
        &[("volume", name)],
    )
}

fn not_found(name: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no volume named {name}"))
}

/// What tells this process from one that is gone: the boot it runs in and when it started.
#[cfg(target_os = "linux")]
fn identity() -> io::Result<(String, u64)> {
    let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned();
    if boot_id.is_empty() {
        return Err(io::Error::other(
            "cannot determine the current boot identity",
        ));
    }
    let started = process_start(std::process::id())
        .ok_or_else(|| io::Error::other("cannot determine host process identity"))?;
    Ok((boot_id, started))
}

/// Only Linux shares directories, so nothing is copied elsewhere and nothing is to be told apart.
#[cfg(not(target_os = "linux"))]
fn identity() -> io::Result<(String, u64)> {
    Ok((String::new(), 0))
}

#[cfg(not(target_os = "linux"))]
fn creator_alive(_: u32, _: i64) -> bool {
    true
}

#[cfg(target_os = "linux")]
fn creator_alive(pid: u32, started: i64) -> bool {
    if let Some(current) = process_start(pid) {
        return u64::try_from(started) == Ok(current);
    }
    let Ok(pid) = i32::try_from(pid) else {
        return true;
    };
    if pid == 0 {
        return true;
    }
    // An unreadable /proc entry is not proof of death: retain the copy unless ESRCH confirms it.
    (unsafe { libc::kill(pid, 0) }) == 0
        || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    sys::random(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn ready_row(
    conn: &rusqlite::Connection,
    owner: u32,
    name: &str,
) -> io::Result<Option<VolumeManifest>> {
    conn.query_row(
        "SELECT id, path FROM volumes WHERE owner_uid = ?1 AND name = ?2 AND state = 'ready'",
        params![owner, name],
        |row| {
            Ok(VolumeManifest {
                name: name.to_owned(),
                id: row.get(0)?,
                path: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(sql)
}

/// One live use of a registration. Different machines may hold it simultaneously.
#[derive(Debug)]
pub struct VolumeLease {
    path: PathBuf,
    _lock: Locked,
}

impl VolumeLease {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug)]
pub struct VolumeStore {
    locks: PathBuf,
    data: PathBuf,
    db: Arc<Database>,
    system: bool,
    boot_id: String,
    process_start: u64,
}

impl VolumeStore {
    pub fn open(store_root: &Path) -> io::Result<Self> {
        Self::open_for_mode(store_root, crate::install::is_system())
    }

    pub(crate) fn open_for_mode(store_root: &Path, system: bool) -> io::Result<Self> {
        Self::open_with_database(store_root, system, |root| {
            Database::open(root).map(Arc::new)
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn open_volatile(storage: &crate::RuntimeStorage) -> io::Result<Self> {
        let store = storage.session().join("store");
        storage.create_dir_all(&store)?;
        Self::open_with_database(&storage.logical_path(&store)?, false, |_| {
            Ok(storage.database())
        })
    }

    pub(crate) fn open_with_database(
        store_root: &Path,
        system: bool,
        open_database: impl FnOnce(&Path) -> io::Result<Arc<Database>>,
    ) -> io::Result<Self> {
        let db = open_database(store_root)?;
        let locks = store_root.join("volume-locks");
        sys::create_private_dir_all(&locks)?;
        let data = if system {
            PathBuf::from("/var/lib/nestlet-shared-volumes")
        } else {
            store_root.join("volume-data")
        };
        create_parent(&data, system)?;
        let (boot_id, process_start) = identity()?;
        let store = Self {
            locks,
            data,
            db,
            system,
            boot_id,
            process_start,
        };
        store.recover_copies()?;
        Ok(store)
    }

    fn lock_path(&self, id: &str) -> PathBuf {
        self.locks.join(id)
    }

    fn owner_dir(&self, owner: u32) -> io::Result<PathBuf> {
        let parent = self.data.join(owner.to_string());
        create_parent(&parent, self.system)?;
        Ok(parent)
    }

    fn copy_path(&self, owner: u32, id: &str) -> io::Result<PathBuf> {
        if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid copy identifier",
            ));
        }
        let parent = self.owner_dir(owner)?.join("copies");
        create_parent(&parent, self.system)?;
        Ok(parent.join(id))
    }

    /// Allocate a copy whose root its owner cannot replace in a system host.
    pub(crate) fn allocate_copy(&self, owner: u32) -> io::Result<PathBuf> {
        let id = random_id()?;
        let path = self.copy_path(owner, &id)?;
        sys::create_private_dir(&path)?;
        if self.system
            && let Err(error) = chown(&path, Some(owner), None)
        {
            let _ = fs::remove_dir(&path);
            return Err(error);
        }
        if let Err(error) = self.db.write(|tx| {
            tx.execute(
                "INSERT INTO volume_copies (id, owner_uid, boot_id, creator_pid, creator_start) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, owner, self.boot_id, std::process::id(), self.process_start as i64],
            ).map_err(sql)?;
            Ok(())
        }) {
            let _ = fs::remove_dir(&path);
            return Err(error);
        }
        Ok(path)
    }

    /// Remove only a registered copy owned by this host process.
    pub(crate) fn remove_copy(&self, owner: u32, path: &Path) -> io::Result<()> {
        let id = path
            .file_name()
            .and_then(|id| id.to_str())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid copy path"))?;
        if self.copy_path(owner, id)? != path {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "copy path is outside managed storage",
            ));
        }
        self.db.write(|tx| {
            let registered: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM volume_copies WHERE id = ?1 AND owner_uid = ?2 AND boot_id = ?3 AND creator_pid = ?4 AND creator_start = ?5)",
                params![id, owner, self.boot_id, std::process::id(), self.process_start as i64],
                |row| row.get(0),
            ).map_err(sql)?;
            if !registered {
                return Err(io::Error::new(io::ErrorKind::NotFound, "copy is not owned by this host"));
            }
            remove_copy_directory(path)?;
            tx.execute("DELETE FROM volume_copies WHERE id = ?1", [id]).map_err(sql)?;
            Ok(())
        })
    }

    fn recover_copies(&self) -> io::Result<()> {
        self.db.write(|tx| {
            let entries: Vec<(String, u32, String, u32, i64)> = {
                let mut statement = tx.prepare(
                    "SELECT id, owner_uid, boot_id, creator_pid, creator_start FROM volume_copies"
                ).map_err(sql)?;
                let rows = statement
                    .query_map([], |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    })
                    .map_err(sql)?;
                rows.collect::<Result<_, _>>().map_err(sql)?
            };
            for (id, owner, boot_id, pid, started) in entries {
                if boot_id == self.boot_id && creator_alive(pid, started) {
                    continue;
                }
                remove_copy_directory(&self.copy_path(owner, &id)?)?;
                tx.execute("DELETE FROM volume_copies WHERE id = ?1", [&id])
                    .map_err(sql)?;
            }
            Ok(())
        })
    }

    pub fn manifest(&self, owner: u32, name: &str) -> io::Result<VolumeManifest> {
        valid_name(name)?;
        self.db
            .read(|conn| ready_row(conn, owner, name)?.ok_or_else(|| not_found(name)))
    }

    /// Register an existing directory or create a fresh, owner-accessible managed directory.
    pub fn create(&self, owner: u32, name: &str, path: Option<&str>) -> io::Result<VolumeManifest> {
        valid_name(name)?;
        let id = random_id()?;
        let managed = path.is_none();
        let directory = if let Some(path) = path {
            let path = Path::new(path);
            if !path.is_absolute()
                || path
                    .components()
                    .any(|part| matches!(part, Component::ParentDir))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "volume path must be absolute and contain no parent traversal",
                ));
            }
            path.to_path_buf()
        } else {
            let parent = self.owner_dir(owner)?;
            let path = parent.join(&id);
            sys::create_private_dir(&path)?;
            if self.system {
                chown(&path, Some(owner), None)?;
            }
            path
        };
        let result = (|| {
            validate_as_owner(owner, &directory, self.system)?;
            let path = directory
                .to_str()
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "volume path is not UTF-8")
                })?
                .to_owned();
            let manifest = VolumeManifest {
                name: name.to_owned(),
                id: id.clone(),
                path,
            };
            self.db.write(|tx| {
                if ready_row(tx, owner, name)?.is_some() {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("volume {name} already exists")));
                }
                OpenOptions::new().write(true).create_new(true).private().open(self.lock_path(&id))?;
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs();
                tx.execute(
                    "INSERT INTO volumes (name, id, path, managed, state, owner_uid, created_at) VALUES (?1, ?2, ?3, ?4, 'ready', ?5, ?6)",
                    params![name, id, manifest.path, managed, owner, now as i64],
                ).map_err(sql)?;
                Ok(manifest)
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(self.lock_path(&id));
            if managed {
                let _ = fs::remove_dir(&directory);
            }
        }
        result
    }

    pub fn open_volume(
        &self,
        owner: u32,
        name: &str,
        id: &str,
    ) -> io::Result<(VolumeManifest, bool)> {
        valid_name(name)?;
        self.db.write(|tx| {
            let manifest = ready_row(tx, owner, name)?.ok_or_else(|| not_found(name))?;
            if !id.is_empty() && manifest.id != id {
                return Err(stale(name));
            }
            let file = File::open(self.lock_path(&manifest.id))?;
            let mounted = try_lock(file)?.is_none();
            Ok((manifest, mounted))
        })
    }

    pub fn lease(&self, owner: u32, name: &str, id: &str) -> io::Result<VolumeLease> {
        let manifest = self.manifest(owner, name)?;
        if !id.is_empty() && manifest.id != id {
            return Err(stale(name));
        }
        let lock_path = self.lock_path(&manifest.id);
        let lock = Locked::shared(File::open(&lock_path)?)?;
        if !is_current(lock.file(), &lock_path)? || self.manifest(owner, name)?.id != manifest.id {
            return Err(stale(name));
        }
        Ok(VolumeLease {
            path: manifest.path.into(),
            _lock: lock,
        })
    }

    /// Remove only the registration; both managed and caller-supplied contents are retained.
    pub fn remove(&self, owner: u32, name: &str, id: &str) -> io::Result<VolumeManifest> {
        valid_name(name)?;
        let (manifest, _lock) = self.db.write(|tx| {
            let manifest = ready_row(tx, owner, name)?.ok_or_else(|| not_found(name))?;
            if !id.is_empty() && manifest.id != id {
                return Err(stale(name));
            }
            let lock =
                try_lock(File::open(self.lock_path(&manifest.id))?)?.ok_or_else(|| busy(name))?;
            tx.execute(
                "DELETE FROM volumes WHERE owner_uid = ?1 AND name = ?2 AND id = ?3",
                params![owner, name, manifest.id],
            )
            .map_err(sql)?;
            Ok((manifest, lock))
        })?;
        fs::remove_file(self.lock_path(&manifest.id))?;
        Ok(manifest)
    }
}

/// A directory above those of the owners, which each of them has to pass through.
fn create_parent(path: &Path, system: bool) -> io::Result<()> {
    let mut parent = fs::DirBuilder::new();
    parent.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut parent, 0o711);
    parent.create(path)?;
    if system {
        protect_parent(path)?;
    }
    Ok(())
}

/// Windows has no system hosts, the only ones with more owners than their own user.
#[cfg(windows)]
fn protect_parent(_: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// See [`protect_parent`].
#[cfg(windows)]
fn chown(_: &Path, _: Option<u32>, _: Option<u32>) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
fn protect_parent(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} must be a root-owned directory", path.display()),
        ));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o711))
}

fn remove_copy_directory(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn validate_as_owner(owner: u32, path: &Path, system: bool) -> io::Result<()> {
    if !system {
        if owner != sys::user_id() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "volume owner differs from host user",
            ));
        }
        return crate::volume_path::validate(path);
    }
    let output = Command::new("/usr/bin/systemd-run")
        .args([
            "--quiet",
            "--wait",
            "--pipe",
            "--collect",
            "--property=NoNewPrivileges=yes",
        ])
        .arg(format!("--uid={owner}"))
        .arg(std::env::current_exe()?)
        .arg("--volume-validate")
        .arg(path)
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "cannot access volume as uid {owner}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ))
    }
}

/// Validate absolute, distinct, non-overlapping guest mount paths.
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

// Only Linux hosts share directories.
#[cfg(all(test, target_os = "linux"))]
#[path = "../tests/unit/volumes.rs"]
mod tests;
