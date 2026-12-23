//! The host's durable metadata: one SQLite database per store, `<store>/nestlet.db`.
//!
//! Every host process that uses a store opens the same file. Writes are immediate transactions
//! in WAL mode with `synchronous=FULL`, so a reported success is on disk and a killed host
//! leaves either the old state or the new one. The schema version is `PRAGMA user_version`;
//! migrations only go forward and a database newer than the host is refused untouched. Heavy
//! data (disks, images, volume contents) stays in files. WAL needs a local file system.
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nestlet_vmm::sys::PrivateFile;
use rusqlite::{Connection, Transaction, TransactionBehavior};

/// Statement lists indexed by the version they migrate to, minus one.
const MIGRATIONS: [&str; 5] = [
    "CREATE TABLE volumes (
        name TEXT PRIMARY KEY,
        id TEXT NOT NULL,
        bytes INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('creating', 'ready', 'removing')),
        owner_uid INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        creator_pid INTEGER,
        creator_start INTEGER
    ) STRICT",
    // Machines a host keeps across a restart; `request` is the CreateMachineRequest as protobuf.
    "CREATE TABLE machines (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('creating', 'kept', 'removing')),
        clean INTEGER NOT NULL,
        request BLOB NOT NULL,
        image_reference TEXT NOT NULL,
        image_digest TEXT NOT NULL,
        owner_uid INTEGER NOT NULL,
        created_at INTEGER NOT NULL
    ) STRICT;
    CREATE UNIQUE INDEX machines_name ON machines (name) WHERE name != ''",
    // A system host: names belong to their owner, and a sealed disk to the user who sealed it.
    "CREATE TABLE volumes_by_owner (
        name TEXT NOT NULL,
        id TEXT NOT NULL,
        bytes INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('creating', 'ready', 'removing')),
        owner_uid INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        creator_pid INTEGER,
        creator_start INTEGER,
        stem TEXT NOT NULL UNIQUE,
        PRIMARY KEY (owner_uid, name)
    ) STRICT;
    INSERT INTO volumes_by_owner SELECT name, id, bytes, state, owner_uid, created_at,
        creator_pid, creator_start, name FROM volumes;
    DROP TABLE volumes;
    ALTER TABLE volumes_by_owner RENAME TO volumes;
    DROP INDEX machines_name;
    CREATE UNIQUE INDEX machines_name ON machines (owner_uid, name) WHERE name != '';
    CREATE TABLE disk_owners (id TEXT PRIMARY KEY, owner_uid INTEGER NOT NULL) STRICT",
    // Old image-backed volumes must be resolved by the operator before this migration.
    "DROP TABLE volumes;
    CREATE TABLE volumes (
        name TEXT NOT NULL,
        id TEXT NOT NULL UNIQUE,
        path TEXT NOT NULL,
        managed INTEGER NOT NULL CHECK (managed IN (0, 1)),
        state TEXT NOT NULL CHECK (state IN ('creating', 'ready', 'removing')),
        owner_uid INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        creator_pid INTEGER,
        creator_start INTEGER,
        PRIMARY KEY (owner_uid, name)
    ) STRICT;
    CREATE TABLE volume_copies (
        id TEXT PRIMARY KEY,
        owner_uid INTEGER NOT NULL,
        boot_id TEXT NOT NULL,
        creator_pid INTEGER NOT NULL,
        creator_start INTEGER NOT NULL
    ) STRICT",
    // Disk snapshots; `creator` is the staging area of the process that takes one.
    "CREATE TABLE snapshots (
        id TEXT PRIMARY KEY,
        owner_uid INTEGER NOT NULL,
        name TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('creating', 'ready')),
        source_machine_id TEXT NOT NULL,
        disk_id TEXT NOT NULL,
        image_digest TEXT NOT NULL,
        image_reference TEXT NOT NULL,
        cpus INTEGER NOT NULL,
        memory_mib INTEGER NOT NULL,
        bytes INTEGER NOT NULL,
        created_unix_ms INTEGER NOT NULL,
        creator TEXT NOT NULL,
        UNIQUE (owner_uid, name)
    ) STRICT",
];

/// The version this build writes; it refuses a database at a newer one.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

pub(crate) fn sql(error: rusqlite::Error) -> io::Error {
    io::Error::other(format!("state database: {error}"))
}

#[derive(Debug)]
pub struct Database {
    conn: Mutex<Connection>,
}

fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

fn migrate(tx: &Transaction<'_>, current: i64) -> rusqlite::Result<()> {
    for migration in &MIGRATIONS[current as usize..] {
        tx.execute_batch(migration)?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)
}

impl Database {
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn in_memory() -> io::Result<Self> {
        let mut conn = Connection::open_in_memory().map_err(sql)?;
        conn.pragma_update(None, "temp_store", "MEMORY")
            .map_err(sql)?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(sql)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        migrate(&tx, 0).map_err(sql)?;
        tx.commit().map_err(sql)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open or create `<store_root>/nestlet.db`, migrating it forward. A file that is not a
    /// database, or one written by a newer host, is an error and is left as it was.
    pub fn open(store_root: &Path) -> io::Result<Self> {
        let path = store_root.join("nestlet.db");
        let failed = |kind, detail: String| {
            io::Error::new(kind, format!("state database {}: {detail}", path.display()))
        };
        let bad = |detail| failed(io::ErrorKind::InvalidData, detail);
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .private()
            .open(&path)?;
        let mut conn = Connection::open(&path).map_err(|e| bad(e.to_string()))?;
        // The version of a database that a newer host wrote.
        let configure = |conn: &mut Connection| -> rusqlite::Result<Option<i64>> {
            conn.busy_timeout(Duration::from_secs(30))?;
            let found = version(conn)?;
            if found > SCHEMA_VERSION {
                return Ok(Some(found));
            }
            conn.pragma_update(None, "synchronous", "FULL")?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
            if found < SCHEMA_VERSION {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                // Another host may have migrated while this one waited for the lock.
                let current = version(&tx)?;
                if current > SCHEMA_VERSION {
                    return Ok(Some(current));
                }
                if (1..4).contains(&current) {
                    let legacy: i64 =
                        tx.query_row("SELECT COUNT(*) FROM volumes", [], |row| row.get(0))?;
                    if legacy != 0 {
                        return Err(rusqlite::Error::InvalidParameterName(
                            "legacy image volumes exist; resolve them before upgrading (data is preserved)"
                                .to_owned(),
                        ));
                    }
                }
                migrate(&tx, current)?;
                tx.commit()?;
            }
            conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0))?;
            Ok(None)
        };
        // Switching to WAL and reading the first page do not always wait for the busy timeout
        // when another host is opening the same new store, so a busy answer is retried here.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            match configure(&mut conn) {
                Ok(None) => break,
                Ok(Some(newer)) => {
                    return Err(failed(
                        io::ErrorKind::Unsupported,
                        format!(
                            "schema version {newer} is newer than the {SCHEMA_VERSION} this host knows"
                        ),
                    ));
                }
                Err(rusqlite::Error::InvalidParameterName(text)) => return Err(bad(text)),
                Err(rusqlite::Error::SqliteFailure(failure, _))
                    if matches!(
                        failure.code,
                        rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                    ) && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(other) => return Err(bad(other.to_string())),
            }
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub(crate) fn set_disk_owner(&self, id: &str, owner: u32) -> io::Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO disk_owners (id, owner_uid) VALUES (?1, ?2)",
                rusqlite::params![id, owner],
            )
            .map_err(sql)
            .map(|_| ())
        })
    }

    pub(crate) fn disk_owner(&self, id: &str) -> io::Result<Option<u32>> {
        self.read(|conn| {
            rusqlite::OptionalExtension::optional(conn.query_row(
                "SELECT owner_uid FROM disk_owners WHERE id = ?1",
                [id],
                |row| row.get(0),
            ))
            .map_err(sql)
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> io::Result<T>) -> io::Result<T> {
        f(&self.conn())
    }

    /// Run `f` in an immediate transaction: it commits when `f` returns `Ok` and rolls back
    /// otherwise.
    pub fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> io::Result<T>) -> io::Result<T> {
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let value = f(&tx)?;
        tx.commit().map_err(sql)?;
        Ok(value)
    }
}

/// The start time of a process in clock ticks since boot, from `/proc/<pid>/stat`. Together
/// with the pid it tells a live process from a new one that reused the pid.
#[cfg(target_os = "linux")]
pub fn process_start(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name may contain spaces and parentheses; the fields follow the last `)`.
    let after = &stat[stat.rfind(')')? + 1..];
    after.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(test)]
#[path = "../tests/unit/state.rs"]
mod tests;
