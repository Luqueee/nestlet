//! Durable data volumes: named raw ext4 images that outlive machines and belong to at most
//! one running machine at a time.
//!
//! The registry is the `volumes` table of the store's database ([`crate::state`]); the data is
//! `<store>/volumes/<name>.img`. A volume exists when its row is `ready`; it belongs to the user who created it, and the image is `<stem>.img` where the `stem` column is the name for volumes older than system hosts and `<uid>+<name>` after. Creation and removal
//! are two-phase, with the middle state in the row (`creating` carries the creator's pid and
//! start time, `removing` is finished by whoever opens the store next), so a host killed
//! half-way leaves something the next host can resolve. An image without a row may be user
//! data: it is logged and never deleted. Ownership is an exclusive `flock` on the image held by
//! a [`VolumeLease`]; the kernel drops it when the host process ends, so a crashed owner never
//! leaves a volume locked.
use crate::host_grpc::reason::{self, ErrorReason};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};

use crate::flock::{Locked, try_lock};
use crate::state::{Database, process_start, sql};
use crate::system_disks::{is_current, valid_name};

/// Smallest volume `mkfs.ext4` formats with a journal.
pub const MIN_VOLUME_BYTES: u64 = 16 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VolumeLimits {
    /// Largest single volume.
    pub max_volume_bytes: u64,
    /// Sum of the sizes of all volumes on the host.
    pub total_bytes: u64,
    /// Sum of the sizes of one user's volumes; none by default.
    pub per_owner_bytes: Option<u64>,
}

impl Default for VolumeLimits {
    fn default() -> Self {
        Self {
            max_volume_bytes: 64 << 30,
            total_bytes: 256 << 30,
            per_owner_bytes: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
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
    db: Database,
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

/// Whether the process that began a creation is still the one running.
fn creator_alive(pid: Option<i64>, start: Option<i64>) -> bool {
    match (pid, start) {
        (Some(pid), Some(start)) => {
            u32::try_from(pid).is_ok_and(|pid| process_start(pid) == u64::try_from(start).ok())
        }
        _ => false,
    }
}

/// The volume `owner` calls `name` when its row is `ready`, and the file stem of its image.
fn ready_row(
    conn: &rusqlite::Connection,
    owner: u32,
    name: &str,
) -> io::Result<Option<(VolumeManifest, String)>> {
    conn.query_row(
        "SELECT bytes, id, stem FROM volumes
         WHERE owner_uid = ?1 AND name = ?2 AND state = 'ready'",
        params![owner, name],
        |row| {
            Ok((
                VolumeManifest {
                    name: name.to_owned(),
                    bytes: row.get::<_, i64>(0)? as u64,
                    id: row.get(1)?,
                },
                row.get(2)?,
            ))
        },
    )
    .optional()
    .map_err(sql)
}

/// The file stem of a new volume's image: the owner tells two users' volumes of one name apart,
/// and `+` is not a name character, so no two volumes share a stem.
fn new_stem(owner: u32, name: &str) -> String {
    format!("{owner}+{name}")
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl VolumeStore {
    /// Open or create the volume directory and the registry under a system disk store root,
    /// finishing what a creation or removal that did not finish left behind.
    pub fn open(store_root: &Path, limits: VolumeLimits) -> io::Result<Self> {
        let root = store_root.join("volumes");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
        let store = Self {
            root: fs::canonicalize(root)?,
            limits,
            db: Database::open(store_root)?,
        };
        store.reconcile_rows()?;
        store.sweep_files()?;
        Ok(store)
    }

    pub fn limits(&self) -> VolumeLimits {
        self.limits
    }

    /// `stem` is the `stem` column of the volume's row.
    fn image(&self, stem: &str) -> PathBuf {
        self.root.join(format!("{stem}.img"))
    }

    fn temporary(&self, stem: &str) -> PathBuf {
        self.root.join(format!(".create-{stem}.img"))
    }

    /// Finish the creations whose creator died and the removals that were interrupted. Each
    /// row is re-read inside the transaction that resolves it, so a creation that is alive,
    /// or a name already created again, is never disturbed.
    fn reconcile_rows(&self) -> io::Result<()> {
        let pending: Vec<String> = self.db.read(|conn| {
            let mut statement = conn
                .prepare("SELECT stem FROM volumes WHERE state != 'ready'")
                .map_err(sql)?;
            statement
                .query_map([], |row| row.get(0))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)
        })?;
        for stem in pending {
            self.db.write(|tx| {
                let row: Option<(String, Option<i64>, Option<i64>)> = tx
                    .query_row(
                        "SELECT state, creator_pid, creator_start FROM volumes WHERE stem = ?1",
                        [&stem],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
                    .map_err(sql)?;
                let finished = match row {
                    Some((state, pid, start)) if state == "creating" => {
                        if creator_alive(pid, start) {
                            return Ok(());
                        }
                        remove_if_present(&self.temporary(&stem))?;
                        remove_if_present(&self.image(&stem))?;
                        true
                    }
                    Some((state, _, _)) if state == "removing" => {
                        match File::open(self.image(&stem)) {
                            Ok(file) => {
                                // A machine that still holds the image keeps the row for later.
                                let Some(_lock) = try_lock(file)? else {
                                    return Ok(());
                                };
                                remove_if_present(&self.image(&stem))?;
                                true
                            }
                            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                            Err(error) => return Err(error),
                        }
                    }
                    // Ready by now, or gone: nothing to finish.
                    _ => false,
                };
                if finished {
                    tx.execute("DELETE FROM volumes WHERE stem = ?1", [&stem])
                        .map_err(sql)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Delete the temporary files of creations that no longer exist, and log the images the
    /// registry does not know without touching them.
    fn sweep_files(&self) -> io::Result<()> {
        // Listing before reading the rows: a file seen here had its row committed first.
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            files.push(entry?.file_name().to_string_lossy().into_owned());
        }
        let known: HashSet<String> = self.db.read(|conn| {
            let mut statement = conn.prepare("SELECT stem FROM volumes").map_err(sql)?;
            statement
                .query_map([], |row| row.get(0))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)
        })?;
        for file in files {
            if let Some(stem) = file
                .strip_prefix(".create-")
                .and_then(|rest| rest.strip_suffix(".img"))
            {
                if !known.contains(stem) {
                    remove_if_present(&self.root.join(&file))?;
                }
            } else if let Some(stem) = file.strip_suffix(".img").filter(|_| !file.starts_with('.'))
                && !known.contains(stem)
            {
                eprintln!(
                    "nestlet-host: {} has no entry in the volume registry; it is kept untouched",
                    self.root.join(&file).display()
                );
            }
        }
        Ok(())
    }

    /// The volume `owner` calls `name`, and the stem of its image.
    fn find(&self, owner: u32, name: &str) -> io::Result<(VolumeManifest, String)> {
        valid_name(name)?;
        self.db
            .read(|conn| ready_row(conn, owner, name))?
            .ok_or_else(|| not_found(name))
    }

    pub fn manifest(&self, owner: u32, name: &str) -> io::Result<VolumeManifest> {
        self.find(owner, name).map(|(manifest, _)| manifest)
    }

    /// Create an empty ext4 volume of `bytes` for `owner`. Nothing is visible until it is
    /// complete.
    pub fn create(&self, owner: u32, name: &str, bytes: u64) -> io::Result<VolumeManifest> {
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
        let stored = i64::try_from(bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "volume size too large"))?;
        // A creation that died under this name would otherwise keep it taken.
        self.reconcile_rows()?;
        let manifest = VolumeManifest {
            name: name.to_owned(),
            bytes,
            id: random_id()?,
        };
        let stem = new_stem(owner, name);
        let pid = std::process::id();
        self.db.write(|tx| {
            let exists = tx
                .query_row(
                    "SELECT 1 FROM volumes WHERE owner_uid = ?1 AND name = ?2",
                    params![owner, name],
                    |_| Ok(()),
                )
                .optional()
                .map_err(sql)?
                .is_some();
            // A file here that no row explains is not ours to replace.
            if exists || self.image(&stem).exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("volume {name} already exists"),
                ));
            }
            let sum = |owner: Option<u32>| -> io::Result<i64> {
                tx.query_row(
                    "SELECT COALESCE(SUM(bytes), 0) FROM volumes
                     WHERE ?1 IS NULL OR owner_uid = ?1",
                    [owner],
                    |row| row.get(0),
                )
                .map_err(sql)
            };
            if sum(None)?.saturating_add(stored) as u64 > self.limits.total_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "the host's volume quota is exhausted",
                ));
            }
            if let Some(limit) = self.limits.per_owner_bytes
                && sum(Some(owner))?.saturating_add(stored) as u64 > limit
            {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "your volume quota is exhausted",
                ));
            }
            let created = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            tx.execute(
                "INSERT INTO volumes
                     (name, id, bytes, state, owner_uid, created_at, creator_pid, creator_start,
                      stem)
                 VALUES (?1, ?2, ?3, 'creating', ?4, ?5, ?6, ?7, ?8)",
                params![
                    name,
                    manifest.id,
                    stored,
                    owner,
                    created as i64,
                    pid,
                    process_start(pid).unwrap_or(0) as i64,
                    stem,
                ],
            )
            .map_err(sql)?;
            Ok(())
        })?;
        let built = self.build(&stem, bytes).and_then(|()| {
            self.db.write(|tx| {
                tx.execute(
                    "UPDATE volumes SET state = 'ready', creator_pid = NULL, creator_start = NULL
                     WHERE stem = ?1 AND state = 'creating'",
                    [&stem],
                )
                .map_err(sql)
                .map(|_| ())
            })
        });
        match built {
            Ok(()) => Ok(manifest),
            Err(error) => {
                let _ = remove_if_present(&self.temporary(&stem));
                let _ = remove_if_present(&self.image(&stem));
                let _ = self.db.write(|tx| {
                    tx.execute("DELETE FROM volumes WHERE stem = ?1", [&stem])
                        .map_err(sql)
                        .map(|_| ())
                });
                Err(error)
            }
        }
    }

    /// Format the image and link it into place.
    fn build(&self, stem: &str, bytes: u64) -> io::Result<()> {
        let temporary = self.temporary(stem);
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.set_len(bytes)?;
        file.sync_all()?;
        drop(file);
        let output = Command::new(crate::host::tool("mkfs.ext4", None)?)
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
        // hard_link never overwrites.
        fs::hard_link(&temporary, self.image(stem))?;
        fs::remove_file(&temporary)?;
        File::open(&self.root)?.sync_all()
    }

    /// The volume `owner` calls `name` and whether a machine currently owns it. A non-empty
    /// `id` must be the one the volume was created with.
    pub fn open_volume(
        &self,
        owner: u32,
        name: &str,
        id: &str,
    ) -> io::Result<(VolumeManifest, bool)> {
        let (manifest, stem) = self.find(owner, name)?;
        if !id.is_empty() && manifest.id != id {
            return Err(stale(name));
        }
        let free = try_lock(File::open(self.image(&stem))?)?.is_some();
        Ok((manifest, !free))
    }

    /// Take exclusive ownership of `owner`'s volume for a machine. A non-empty `id` must be the
    /// one the volume was created with.
    pub fn lease(&self, owner: u32, name: &str, id: &str) -> io::Result<VolumeLease> {
        let (manifest, stem) = self.find(owner, name)?;
        if !id.is_empty() && manifest.id != id {
            return Err(stale(name));
        }
        let path = self.image(&stem);
        let Some(lock) = try_lock(File::open(&path)?)? else {
            return Err(busy(name));
        };
        // A removal that finished after the row was read leaves this lock on a file nobody
        // can name, or on the image of a volume created again under the name.
        if !is_current(lock.file(), &path)? || self.manifest(owner, name)?.id != manifest.id {
            return Err(stale(name));
        }
        Ok(VolumeLease { path, _lock: lock })
    }

    /// Delete an unmounted volume of `owner` and its data. A non-empty `id` must be the one the
    /// volume was created with.
    pub fn remove(&self, owner: u32, name: &str, id: &str) -> io::Result<VolumeManifest> {
        valid_name(name)?;
        // The image stays locked until the row is gone, so no machine can take it meanwhile.
        let (manifest, stem, _image) = self.db.write(|tx| {
            let (manifest, stem) = ready_row(tx, owner, name)?.ok_or_else(|| not_found(name))?;
            if !id.is_empty() && manifest.id != id {
                return Err(stale(name));
            }
            let image = match File::open(self.image(&stem)) {
                Ok(file) => Some(try_lock(file)?.ok_or_else(|| busy(name))?),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            tx.execute(
                "UPDATE volumes SET state = 'removing' WHERE stem = ?1",
                [&stem],
            )
            .map_err(sql)?;
            Ok((manifest, stem, image))
        })?;
        remove_if_present(&self.image(&stem))?;
        self.db.write(|tx| {
            tx.execute(
                "DELETE FROM volumes WHERE stem = ?1 AND state = 'removing'",
                [&stem],
            )
            .map_err(sql)
            .map(|_| ())
        })?;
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
