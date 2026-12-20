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
fn a_database_at_an_older_version_is_migrated_and_keeps_its_rows() {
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
    let db = Database::open(&dir.0).unwrap();
    let (volumes, machines, found) = db
        .read(|conn| {
            let count = |table: &str| {
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get::<_, i64>(0)
                })
                .map_err(sql)
            };
            Ok((
                count("volumes")?,
                count("machines")?,
                version(conn).map_err(sql)?,
            ))
        })
        .unwrap();
    assert_eq!((volumes, machines, found), (1, 0, SCHEMA_VERSION));
    // A volume of an older host keeps the file it already has.
    let stem: String = db
        .read(|conn| {
            conn.query_row("SELECT stem FROM volumes WHERE name = 'data'", [], |row| {
                row.get(0)
            })
            .map_err(sql)
        })
        .unwrap();
    assert_eq!(stem, "data");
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
