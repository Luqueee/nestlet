//! Disk snapshots: machine disks saved under a name until someone deletes them.
//!
//! `<root>/snapshots/<id>` holds the files of one: `disk.qcow2`, and `base.qcow2` when the source
//! ran an image. The base is a hard link to the disk prepared from that image, named by a
//! relative backing path, so a snapshot depends on nothing outside its directory: removing the
//! image, evicting it or upgrading the engine leaves it whole.
//!
//! A row of the state database is what makes a snapshot exist. It is inserted as `creating`,
//! which reserves the name, before the files are complete, and becomes `ready` once they are in
//! place and on disk. A deletion removes the row first. Files without a row, and `creating` rows
//! of processes that are gone, are removed by the next [`SnapshotStore::open`]. Several hosts and
//! embedded runtimes may share one store.
use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{OptionalExtension, params};

use crate::state::{Database, sql};
use crate::system_disks::StagingArea;

/// The machine's own disk.
pub(crate) const DISK: &str = "disk.qcow2";
/// The disk of the image it runs, which [`DISK`] names as its backing file.
pub(crate) const BASE: &str = "base.qcow2";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DiskSnapshot {
    pub id: String,
    pub owner: u32,
    pub name: String,
    pub source_machine_id: String,
    /// The sealed disk the source was started from, when it was.
    pub disk_id: String,
    /// Empty for a system disk machine, like the reference.
    pub image_digest: String,
    pub image_reference: String,
    pub cpus: u32,
    pub memory_mib: u32,
    /// Space of the snapshot's own disk.
    pub bytes: u64,
    pub created_unix_ms: i64,
}

#[derive(Debug)]
pub(crate) struct SnapshotStore {
    root: PathBuf,
    staging: StagingArea,
    db: Arc<Database>,
}

/// The files of a disk that a machine boots from, in a directory of its own that goes with it.
#[derive(Debug)]
pub(crate) struct DiskFiles(PathBuf);

impl DiskFiles {
    pub(crate) fn create(dir: PathBuf) -> io::Result<Self> {
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self(dir))
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.0
    }

    pub(crate) fn disk(&self) -> PathBuf {
        self.0.join(DISK)
    }
}

impl Drop for DiskFiles {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A snapshot being taken. Dropping it before [`Self::commit`] frees the name and its files.
#[derive(Debug)]
pub(crate) struct Reservation<'a> {
    store: &'a SnapshotStore,
    snapshot: DiskSnapshot,
    files: DiskFiles,
    committed: bool,
}

/// Give `from` a second name, or copy it where the file system has no links.
pub(crate) fn link(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to).or_else(|_| fs::copy(from, to).map(|_| ()))
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

const COLUMNS: &str = "id, owner_uid, name, source_machine_id, disk_id, image_digest,
     image_reference, cpus, memory_mib, bytes, created_unix_ms";

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<DiskSnapshot> {
    Ok(DiskSnapshot {
        id: row.get(0)?,
        owner: row.get(1)?,
        name: row.get(2)?,
        source_machine_id: row.get(3)?,
        disk_id: row.get(4)?,
        image_digest: row.get(5)?,
        image_reference: row.get(6)?,
        cpus: row.get(7)?,
        memory_mib: row.get(8)?,
        bytes: row.get::<_, i64>(9)? as u64,
        created_unix_ms: row.get(10)?,
    })
}

impl SnapshotStore {
    /// Open the snapshots below `store_root`, finishing what processes that are gone left behind.
    pub(crate) fn open(store_root: &Path, db: Arc<Database>) -> io::Result<Self> {
        let root = store_root.join("snapshots");
        // Also removes the files that dead processes staged, and creates `root`.
        let staging = StagingArea::open(&root.join(".staging"))?;
        // Before the rows: a directory appears after its row, so one listed here without a row
        // was deleted.
        let mut found = Vec::new();
        for entry in fs::read_dir(&root)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name != ".staging" {
                found.push(name);
            }
        }
        let known: HashSet<String> = db.write(|tx| {
            let mut statement = tx
                .prepare("SELECT id, creator FROM snapshots WHERE state = 'creating'")
                .map_err(sql)?;
            let creating: Vec<(String, String)> = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?;
            for (id, creator) in creating {
                // The staging area of a live process keeps its lock file.
                if !root.join(format!(".staging/{creator}.lock")).exists() {
                    tx.execute("DELETE FROM snapshots WHERE id = ?1", [id])
                        .map_err(sql)?;
                }
            }
            tx.prepare("SELECT id FROM snapshots")
                .map_err(sql)?
                .query_map([], |row| row.get(0))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)
        })?;
        for orphan in found.iter().filter(|id| !known.contains(*id)) {
            // Its space is not free, which the next opening tries again.
            if let Err(error) = fs::remove_dir_all(root.join(orphan))
                && error.kind() != io::ErrorKind::NotFound
            {
                eprintln!("nestlet: cannot remove the deleted snapshot {orphan}: {error}");
            }
        }
        Ok(Self { root, staging, db })
    }

    /// Take the name of `snapshot` for its owner and make a directory for its files.
    pub(crate) fn reserve(&self, snapshot: DiskSnapshot) -> io::Result<Reservation<'_>> {
        let files = DiskFiles::create(self.staging.unique(&snapshot.id))?;
        let creator = self.staging.dir().file_name().unwrap().to_string_lossy();
        self.db.write(|tx| {
            let taken = tx
                .query_row(
                    "SELECT 1 FROM snapshots WHERE owner_uid = ?1 AND name = ?2",
                    params![snapshot.owner, snapshot.name],
                    |_| Ok(()),
                )
                .optional()
                .map_err(sql)?;
            if taken.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "snapshot name is in use",
                ));
            }
            tx.execute(
                "INSERT INTO snapshots (id, owner_uid, name, source_machine_id, disk_id,
                     image_digest, image_reference, cpus, memory_mib, bytes, created_unix_ms,
                     state, creator)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, 'creating', ?11)",
                params![
                    snapshot.id,
                    snapshot.owner,
                    snapshot.name,
                    snapshot.source_machine_id,
                    snapshot.disk_id,
                    snapshot.image_digest,
                    snapshot.image_reference,
                    snapshot.cpus,
                    snapshot.memory_mib,
                    snapshot.created_unix_ms,
                    creator,
                ],
            )
            .map_err(sql)
        })?;
        Ok(Reservation {
            store: self,
            snapshot,
            files,
            committed: false,
        })
    }

    /// The snapshots of `owner` that are complete.
    pub(crate) fn list(&self, owner: u32) -> io::Result<Vec<DiskSnapshot>> {
        self.db.read(|conn| {
            conn.prepare(&format!(
                "SELECT {COLUMNS} FROM snapshots WHERE owner_uid = ?1 AND state = 'ready'"
            ))
            .map_err(sql)?
            .query_map([owner], read)
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)
        })
    }

    pub(crate) fn get(&self, owner: u32, name: &str) -> io::Result<Option<DiskSnapshot>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!(
                    "SELECT {COLUMNS} FROM snapshots
                     WHERE owner_uid = ?1 AND name = ?2 AND state = 'ready'"
                ),
                params![owner, name],
                read,
            )
            .optional()
            .map_err(sql)
        })
    }

    /// Whether the name is taken, also by a snapshot that is not complete yet.
    pub(crate) fn taken(&self, owner: u32, name: &str) -> io::Result<bool> {
        self.db.read(|conn| {
            conn.query_row(
                "SELECT 1 FROM snapshots WHERE owner_uid = ?1 AND name = ?2",
                params![owner, name],
                |_| Ok(()),
            )
            .optional()
            .map(|row| row.is_some())
            .map_err(sql)
        })
    }

    /// The digests of the images that snapshots of any user were taken from.
    #[cfg(target_os = "linux")]
    pub(crate) fn images(&self) -> io::Result<HashSet<String>> {
        self.db.read(|conn| {
            conn.prepare("SELECT DISTINCT image_digest FROM snapshots")
                .map_err(sql)?
                .query_map([], |row| row.get(0))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)
        })
    }

    /// Give a machine its own names for the files of `snapshot` in the new directory `dir`. They
    /// stay when the snapshot is deleted, also by another process.
    pub(crate) fn check_out(&self, snapshot: &DiskSnapshot, dir: PathBuf) -> io::Result<DiskFiles> {
        let files = DiskFiles::create(dir)?;
        let source = self.root.join(&snapshot.id);
        let names: &[&str] = if snapshot.image_digest.is_empty() {
            &[DISK]
        } else {
            &[DISK, BASE]
        };
        for name in names {
            link(&source.join(name), &files.dir().join(name)).map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    io::Error::new(error.kind(), "unknown snapshot")
                } else {
                    error
                }
            })?;
        }
        Ok(files)
    }

    /// Delete `snapshot`; false when it was already gone. Files that cannot be removed now are
    /// removed by a later opening.
    pub(crate) fn remove(&self, snapshot: &DiskSnapshot) -> io::Result<bool> {
        let removed = self.db.write(|tx| {
            tx.execute("DELETE FROM snapshots WHERE id = ?1", [&snapshot.id])
                .map_err(sql)
        })?;
        if removed != 0
            && let Err(error) = fs::remove_dir_all(self.root.join(&snapshot.id))
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!(
                "nestlet: the space of the deleted snapshot {} is not free yet: {error}",
                snapshot.name
            );
        }
        Ok(removed != 0)
    }
}

impl Reservation<'_> {
    /// Where the snapshot's files are written.
    pub(crate) fn dir(&self) -> &Path {
        self.files.dir()
    }

    /// Make the snapshot exist, once its files are complete.
    pub(crate) fn commit(mut self) -> io::Result<DiskSnapshot> {
        let disk = File::open(self.files.disk())?;
        disk.sync_all()?;
        self.snapshot.bytes = disk.metadata()?.blocks() * 512;
        // A copy, where the cache is on another file system, is not on disk yet.
        match File::open(self.files.dir().join(BASE)) {
            Ok(base) => base.sync_all()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        sync_dir(self.files.dir())?;
        fs::rename(self.files.dir(), self.store.root.join(&self.snapshot.id))?;
        sync_dir(&self.store.root)?;
        let ready = self.store.db.write(|tx| {
            tx.execute(
                "UPDATE snapshots SET state = 'ready', bytes = ?2 WHERE id = ?1",
                params![self.snapshot.id, self.snapshot.bytes as i64],
            )
            .map_err(sql)
        })?;
        if ready == 0 {
            return Err(io::Error::other("the snapshot's reservation is gone"));
        }
        self.committed = true;
        Ok(self.snapshot.clone())
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            // The row goes first, so that what cannot be removed is found without one.
            let _ = self.store.remove(&self.snapshot);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/disk_snapshots.rs"]
mod tests;
