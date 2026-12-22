//! Machines a host keeps across its own restart.
//!
//! A detached image machine lives in `<store>/machines/<id>/`: its instance directory (the
//! overlays), hard links to the two base disks the overlays are backed by, and `.lock`. The
//! registry row in the store's database ([`crate::state`]) holds what the machine is: its
//! complete creation request, the image, and whether its VM had exited cleanly (`clean`). The
//! directory is made before the row and removed before it, so a row always has a directory
//! and the host that holds the exclusive `flock` on `.lock` owns the machine: another live
//! host leaves it alone, and the kernel drops the lock when the owner dies.
use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::params;

use crate::flock::{Locked, try_lock};
use crate::state::{Database, sql};

/// A directory without a row and without a lock file is a creation that may still be starting.
const FRESH: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct MachineStore {
    root: PathBuf,
    db: Arc<Database>,
}

/// One machine this host owns: its directory, and the lock that says so.
#[derive(Debug)]
pub struct KeptMachine {
    store: Arc<MachineStore>,
    id: String,
    dir: PathBuf,
    _lock: Locked,
}

/// A machine found at host start whose VM had exited cleanly: the host can list it again.
#[derive(Debug)]
pub struct Adoptable {
    pub machine: KeptMachine,
    pub name: String,
    pub request: Vec<u8>,
    pub image_reference: String,
    pub image_digest: String,
    /// The user who created it.
    pub owner: u32,
}

struct Row {
    id: String,
    name: String,
    state: String,
    clean: bool,
    request: Vec<u8>,
    image_reference: String,
    image_digest: String,
    owner: u32,
}

impl MachineStore {
    /// Open the registry and the machines directory of the store at `store_root`.
    pub fn open(store_root: &Path) -> io::Result<Arc<Self>> {
        Self::open_with_database(store_root, |root| Database::open(root).map(Arc::new))
    }

    pub(crate) fn open_with_database(
        store_root: &Path,
        open_database: impl FnOnce(&Path) -> io::Result<Arc<Database>>,
    ) -> io::Result<Arc<Self>> {
        let root = store_root.join("machines");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
        Ok(Arc::new(Self {
            root: fs::canonicalize(root)?,
            db: open_database(store_root)?,
        }))
    }

    /// Register a machine that is being created and make its directory. The machine is not
    /// kept until [`KeptMachine::publish`].
    pub fn create(
        self: &Arc<Self>,
        id: &str,
        owner: u32,
        name: &str,
        request: Vec<u8>,
        image_reference: &str,
        image_digest: &str,
    ) -> io::Result<KeptMachine> {
        let dir = self.root.join(id);
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let made = (|| -> io::Result<Locked> {
            let file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(dir.join(".lock"))?;
            try_lock(file)?.ok_or_else(|| io::Error::other("a new machine lock is taken"))
        })();
        let lock = match made {
            Ok(lock) => lock,
            Err(error) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(error);
            }
        };
        let created = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let inserted = self.db.write(|tx| {
            if !name.is_empty()
                && tx
                    .query_row(
                        "SELECT 1 FROM machines WHERE owner_uid = ?1 AND name = ?2",
                        params![owner, name],
                        |_| Ok(()),
                    )
                    .map(|()| true)
                    .or_else(|error| match error {
                        rusqlite::Error::QueryReturnedNoRows => Ok(false),
                        other => Err(sql(other)),
                    })?
            {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "machine name is in use",
                ));
            }
            tx.execute(
                "INSERT INTO machines
                     (id, name, state, clean, request, image_reference, image_digest,
                      owner_uid, created_at)
                 VALUES (?1, ?2, 'creating', 0, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    name,
                    request,
                    image_reference,
                    image_digest,
                    owner,
                    created as i64
                ],
            )
            .map_err(sql)
            .map(|_| ())
        });
        if let Err(error) = inserted {
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }
        Ok(KeptMachine {
            store: self.clone(),
            id: id.to_owned(),
            dir,
            _lock: lock,
        })
    }

    fn rows(&self) -> io::Result<Vec<Row>> {
        self.db.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT id, name, state, clean, request, image_reference, image_digest, owner_uid
                     FROM machines ORDER BY created_at, id",
                )
                .map_err(sql)?;
            statement
                .query_map([], |row| {
                    Ok(Row {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        state: row.get(2)?,
                        clean: row.get::<_, i64>(3)? != 0,
                        request: row.get(4)?,
                        image_reference: row.get(5)?,
                        image_digest: row.get(6)?,
                        owner: row.get(7)?,
                    })
                })
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)
        })
    }

    fn forget(&self, id: &str) -> io::Result<()> {
        self.db.write(|tx| {
            tx.execute("DELETE FROM machines WHERE id = ?1", [id])
                .map_err(sql)
                .map(|_| ())
        })
    }

    /// Resolve what an earlier host left and return the machines this host now owns and may
    /// list. A machine another live host owns is left alone; a creation or removal that was
    /// interrupted is finished; a machine whose VM was running when its host died is removed
    /// (its disk may be inconsistent). A machine that cannot be resolved is logged and left.
    pub fn recover(self: &Arc<Self>) -> io::Result<Vec<Adoptable>> {
        // Listing the directories before reading the rows: a directory seen here has its
        // lock, and a creator's row follows its directory.
        let mut dirs = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                dirs.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        let rows = self.rows()?;
        let known: HashSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        let mut owned = Vec::new();
        for row in &rows {
            let dir = self.root.join(&row.id);
            let lock = match File::open(dir.join(".lock")) {
                Ok(file) => match try_lock(file)? {
                    Some(lock) => lock,
                    None => continue,
                },
                // No directory or no lock: nothing can own it, and the row says nothing true.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.discard(&dir, &row.id);
                    continue;
                }
                Err(error) => return Err(error),
            };
            if row.state != "kept" || !row.clean {
                if row.state == "kept" {
                    // A VM of a host that died may still run; the kernel usually ended it.
                    let _ = nestlet_vmm::orphans::reap_dead_hosts(&dir);
                }
                self.discard(&dir, &row.id);
                continue;
            }
            owned.push(Adoptable {
                machine: KeptMachine {
                    store: self.clone(),
                    id: row.id.clone(),
                    dir,
                    _lock: lock,
                },
                name: row.name.clone(),
                request: row.request.clone(),
                image_reference: row.image_reference.clone(),
                image_digest: row.image_digest.clone(),
                owner: row.owner,
            });
        }
        for name in dirs.iter().filter(|name| !known.contains(name.as_str())) {
            let dir = self.root.join(name);
            match File::open(dir.join(".lock")) {
                Ok(file) => {
                    if try_lock(file)?.is_some() {
                        let _ = fs::remove_dir_all(&dir);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let old = fs::metadata(&dir)
                        .and_then(|meta| meta.modified())
                        .ok()
                        .and_then(|time| time.elapsed().ok())
                        .is_some_and(|age| age > FRESH);
                    if old {
                        let _ = fs::remove_dir_all(&dir);
                    }
                }
                Err(_) => {}
            }
        }
        Ok(owned)
    }

    fn discard(&self, dir: &Path, id: &str) {
        let result = match fs::remove_dir_all(dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => self.forget(id),
        };
        if let Err(error) = result {
            eprintln!(
                "nestletd: cannot remove machine {id} ({}): {error}",
                dir.display()
            );
        }
    }
}

impl KeptMachine {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The machine's directory; its instance directory is created inside it.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn update(&self, sql_text: &str) -> io::Result<()> {
        self.store
            .db
            .write(|tx| tx.execute(sql_text, [&self.id]).map_err(sql).map(|_| ()))
    }

    /// The machine booted: it is kept from now on, and a VM is running.
    pub fn publish(&self) -> io::Result<()> {
        self.update("UPDATE machines SET state = 'kept', clean = 0 WHERE id = ?1")
    }

    /// Whether no VM of the machine is running, so a host that dies now loses nothing.
    pub fn set_clean(&self, clean: bool) -> io::Result<()> {
        self.update(if clean {
            "UPDATE machines SET clean = 1 WHERE id = ?1"
        } else {
            "UPDATE machines SET clean = 0 WHERE id = ?1"
        })
    }

    /// Delete the machine: its directory, then its row. Safe to repeat.
    pub fn remove(&self) -> io::Result<()> {
        self.update("UPDATE machines SET state = 'removing' WHERE id = ?1")?;
        match fs::remove_dir_all(&self.dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        self.store.forget(&self.id)
    }
}

#[cfg(test)]
#[path = "../tests/unit/kept.rs"]
mod tests;
