use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("nestlet-state-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_new_store_gets_a_private_database_at_the_current_version() {
    let dir = Dir::new("new");
    let db = Database::open(&dir.0).unwrap();
    let mode = fs::metadata(dir.0.join("nestlet.db"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let found = db.read(|conn| version(conn).map_err(sql)).unwrap();
    assert_eq!(found, SCHEMA_VERSION);
    // Opened again, nothing is migrated twice.
    drop(db);
    let db = Database::open(&dir.0).unwrap();
    assert_eq!(
        db.read(|conn| version(conn).map_err(sql)).unwrap(),
        SCHEMA_VERSION
    );
}

#[test]
fn in_memory_stores_share_one_database_without_sharing_with_other_runtimes_or_daemon() {
    use std::sync::{Arc, Barrier, mpsc};
    use std::time::Duration;

    fn schema(db: &Database) -> Vec<(String, String, String)> {
        db.read(|conn| {
            let mut query = conn
                .prepare(
                    "SELECT type, name, coalesce(sql, '') FROM sqlite_master \
                     WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
                )
                .map_err(sql)?;
            let rows = query
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .map_err(sql)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql)
        })
        .unwrap()
    }

    let first = Dir::new("memory-first");
    let second = Dir::new("memory-second");
    let daemon = Dir::new("memory-daemon");
    let db = Arc::new(Database::in_memory().unwrap());
    let other_db = Arc::new(Database::in_memory().unwrap());
    let daemon_db = Database::open(&daemon.0).unwrap();
    assert_eq!(schema(&db), schema(&daemon_db));
    assert_eq!(
        db.read(|conn| version(conn).map_err(sql)).unwrap(),
        SCHEMA_VERSION
    );

    let disks =
        Arc::new(crate::SystemDiskStore::open_with_database(&first.0, |_| Ok(db.clone())).unwrap());
    let volumes = Arc::new(
        crate::VolumeStore::open_with_database(&first.0, false, |_| Ok(db.clone())).unwrap(),
    );
    let machines =
        crate::kept::MachineStore::open_with_database(&first.0, |_| Ok(db.clone())).unwrap();
    let other =
        crate::VolumeStore::open_with_database(&second.0, false, |_| Ok(other_db.clone())).unwrap();
    let daemon_volumes = crate::VolumeStore::open_for_mode(&daemon.0, false).unwrap();
    let owner = rustix::process::geteuid().as_raw();

    let barrier = Arc::new(Barrier::new(3));
    let (done, completed) = mpsc::channel();
    {
        let (barrier, done, disks) = (barrier.clone(), done.clone(), disks.clone());
        std::thread::spawn(move || {
            barrier.wait();
            for index in 0..16 {
                let id = format!("disk{index}");
                disks.set_owner(&id, owner).unwrap();
                disks.visible_to(&id, owner).unwrap();
                assert_eq!(
                    disks
                        .visible_to(&id, owner.wrapping_add(1))
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::NotFound
                );
            }
            done.send(()).unwrap();
        });
    }
    {
        let (barrier, done, volumes) = (barrier.clone(), done.clone(), volumes.clone());
        std::thread::spawn(move || {
            barrier.wait();
            for index in 0..16 {
                let name = format!("volume{index}");
                let volume = volumes.create(owner, &name, None).unwrap();
                assert_eq!(volumes.manifest(owner, &name).unwrap(), volume);
            }
            done.send(()).unwrap();
        });
    }
    {
        let (barrier, done, machines) = (barrier, done, machines.clone());
        std::thread::spawn(move || {
            barrier.wait();
            for index in 0..16 {
                let id = format!("machine{index}");
                let machine = machines
                    .create(&id, owner, &id, Vec::new(), "", "")
                    .unwrap();
                machine.publish().unwrap();
            }
            done.send(()).unwrap();
        });
    }
    for _ in 0..3 {
        completed.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    assert_eq!(
        other.manifest(owner, "volume0").unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        daemon_volumes
            .manifest(owner, "volume0")
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    db.read(|conn| {
        for table in ["machines", "volumes", "disk_owners"] {
            let count: i64 = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .map_err(sql)?;
            assert_eq!(count, 16, "{table}");
        }
        Ok(())
    })
    .unwrap();
    assert!(!first.0.join("nestlet.db").exists());
    assert!(!second.0.join("nestlet.db").exists());
    assert!(daemon.0.join("nestlet.db").is_file());
}

#[test]
fn an_older_database_with_image_volumes_is_refused_without_losing_data() {
    let dir = Dir::new("older");
    {
        let conn = Connection::open(dir.0.join("nestlet.db")).unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute(
            "INSERT INTO volumes (name, id, bytes, state, owner_uid, created_at)
             VALUES ('data', 'id', 1, 'ready', 0, 0)",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
    }
    let error = Database::open(&dir.0).unwrap_err();
    assert!(
        error.to_string().contains("legacy image volumes"),
        "{error}"
    );
    let conn = Connection::open(dir.0.join("nestlet.db")).unwrap();
    assert_eq!(version(&conn).unwrap(), 1);
    let id: String = conn
        .query_row("SELECT id FROM volumes WHERE name = 'data'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(id, "id");
}

#[test]
fn an_older_database_without_image_volumes_is_migrated() {
    let dir = Dir::new("older-empty");
    let conn = Connection::open(dir.0.join("nestlet.db")).unwrap();
    conn.execute_batch(MIGRATIONS[0]).unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    drop(conn);
    let db = Database::open(&dir.0).unwrap();
    assert_eq!(
        db.read(|conn| version(conn).map_err(sql)).unwrap(),
        SCHEMA_VERSION
    );
}

#[test]
fn a_database_newer_than_the_host_is_refused_and_left_unchanged() {
    let dir = Dir::new("newer");
    let path = dir.0.join("nestlet.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
    }
    let before = fs::read(&path).unwrap();
    let error = Database::open(&dir.0).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    let text = error.to_string();
    assert!(text.contains(path.to_str().unwrap()), "{text}");
    assert!(
        text.contains("99") && text.contains(&SCHEMA_VERSION.to_string()),
        "{text}"
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_file_that_is_not_a_database_stops_the_host_and_is_not_replaced() {
    let dir = Dir::new("damaged");
    let path = dir.0.join("nestlet.db");
    let garbage = vec![0x5a; 4096];
    fs::write(&path, &garbage).unwrap();
    let error = Database::open(&dir.0).unwrap_err();
    assert!(
        error.to_string().contains(path.to_str().unwrap()),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), garbage);
}

#[test]
fn a_process_start_time_identifies_the_live_process_and_not_a_dead_one() {
    let me = std::process::id();
    let start = process_start(me).unwrap();
    assert_eq!(process_start(me), Some(start));
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    assert_eq!(process_start(pid), None);
}

/// A store written by a host of schema `version`, holding one image volume and one machine.
fn written_by_version(dir: &Dir, version: usize, volumes: bool) {
    let conn = Connection::open(dir.0.join("nestlet.db")).unwrap();
    for migration in &MIGRATIONS[..version] {
        conn.execute_batch(migration).unwrap();
    }
    if volumes {
        let stem = if version >= 3 { ", stem" } else { "" };
        let value = if version >= 3 { ", 'data'" } else { "" };
        conn.execute(
            &format!(
                "INSERT INTO volumes (name, id, bytes, state, owner_uid, created_at{stem})
                 VALUES ('data', 'old-id', 1048576, 'ready', 7, 0{value})"
            ),
            [],
        )
        .unwrap();
    }
    if version >= 2 {
        conn.execute(
            "INSERT INTO machines (id, name, state, clean, request, image_reference, image_digest,
                owner_uid, created_at) VALUES ('m1', 'web', 'kept', 1, x'00', 'app', 'sha256:x', 7, 0)",
            [],
        )
        .unwrap();
    }
    conn.pragma_update(None, "user_version", version as i64)
        .unwrap();
}

fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut statement = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn image_volumes_of_any_older_schema_stop_the_host_and_stay_as_they_were() {
    for version in 1..=3 {
        let dir = Dir::new(&format!("legacy-v{version}"));
        written_by_version(&dir, version, true);
        for _ in 0..2 {
            let error = Database::open(&dir.0).unwrap_err();
            assert!(
                error.to_string().contains("legacy image volumes"),
                "v{version}: {error}"
            );
        }
        let conn = Connection::open(dir.0.join("nestlet.db")).unwrap();
        assert_eq!(version_of(&conn), version as i64, "v{version} was migrated");
        assert!(
            columns(&conn, "volumes").contains(&"bytes".to_owned()),
            "v{version}"
        );
        let (id, bytes, owner): (String, i64, i64) = conn
            .query_row("SELECT id, bytes, owner_uid FROM volumes", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(
            (id.as_str(), bytes, owner),
            ("old-id", 1_048_576, 7),
            "v{version}"
        );
    }
}

fn version_of(conn: &Connection) -> i64 {
    version(conn).unwrap()
}

#[test]
fn a_store_without_image_volumes_moves_to_directory_registrations_and_keeps_its_machines() {
    for version in 1..=3 {
        let dir = Dir::new(&format!("empty-v{version}"));
        written_by_version(&dir, version, false);
        drop(Database::open(&dir.0).unwrap());
        let conn = Connection::open(dir.0.join("nestlet.db")).unwrap();
        assert_eq!(version_of(&conn), SCHEMA_VERSION);
        let found = columns(&conn, "volumes");
        for column in ["name", "id", "path", "managed", "state", "owner_uid"] {
            assert!(
                found.contains(&column.to_owned()),
                "v{version}: no {column}"
            );
        }
        assert!(
            !found.contains(&"bytes".to_owned()),
            "v{version}: size column kept"
        );
        if version >= 2 {
            let name: String = conn
                .query_row("SELECT name FROM machines WHERE id = 'm1'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(name, "web");
        }
    }
}

#[test]
fn a_refused_store_opens_once_the_operator_has_removed_the_image_volumes() {
    let dir = Dir::new("resolved");
    written_by_version(&dir, 3, true);
    assert!(Database::open(&dir.0).is_err());
    Connection::open(dir.0.join("nestlet.db"))
        .unwrap()
        .execute("DELETE FROM volumes", [])
        .unwrap();
    drop(Database::open(&dir.0).unwrap());
}

#[test]
fn registrations_are_unique_by_owner_and_name_and_by_id() {
    let dir = Dir::new("unique");
    let db = Database::open(&dir.0).unwrap();
    let insert = |name: &str, id: &str, owner: i64, state: &str| {
        db.write(|tx| {
            tx.execute(
                "INSERT INTO volumes (name, id, path, managed, state, owner_uid, created_at)
                 VALUES (?1, ?2, '/srv/x', 0, ?3, ?4, 0)",
                rusqlite::params![name, id, state, owner],
            )
            .map(drop)
            .map_err(sql)
        })
    };
    insert("data", "a", 1, "ready").unwrap();
    // Another user may use the name; the same user may not, and no id repeats.
    insert("data", "b", 2, "ready").unwrap();
    assert!(insert("data", "c", 1, "ready").is_err());
    assert!(insert("other", "a", 1, "ready").is_err());
    assert!(insert("other", "d", 1, "bogus").is_err());
    let count: i64 = db
        .read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM volumes", [], |r| r.get(0))
                .map_err(sql)
        })
        .unwrap();
    assert_eq!(count, 2);
}
