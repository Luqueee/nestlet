use super::*;

const OWNER: u32 = 1000;

fn open(root: &Path) -> SnapshotStore {
    SnapshotStore::open(root, Arc::new(Database::open(root).unwrap())).unwrap()
}

fn snapshot(id: &str, name: &str) -> DiskSnapshot {
    DiskSnapshot {
        id: id.into(),
        owner: OWNER,
        name: name.into(),
        source_machine_id: "m".into(),
        image_digest: "sha256:a".into(),
        image_reference: "app".into(),
        cpus: 2,
        memory_mib: 512,
        created_unix_ms: 7,
        ..Default::default()
    }
}

fn take(store: &SnapshotStore, id: &str, name: &str) -> DiskSnapshot {
    let reserved = store.reserve(snapshot(id, name)).unwrap();
    fs::write(reserved.dir().join(DISK), id).unwrap();
    fs::write(reserved.dir().join(BASE), "base").unwrap();
    reserved.commit().unwrap()
}

/// The snapshot directories, and what is staged.
fn files(root: &Path) -> (usize, usize) {
    let count = |dir: &Path| walk(dir).iter().filter(|path| path.ends_with(DISK)).count();
    let snapshots = root.join("snapshots");
    let staged = count(&snapshots.join(".staging"));
    (count(&snapshots) - staged, staged)
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_snapshot_is_there_for_the_next_process_and_only_for_its_owner() {
    let dir = tempfile::tempdir().unwrap();
    let taken = take(&open(dir.path()), "id-1", "ready");
    assert!(taken.bytes > 0);

    let store = open(dir.path());
    assert_eq!(store.list(OWNER).unwrap(), std::slice::from_ref(&taken));
    assert_eq!(store.get(OWNER, "ready").unwrap(), Some(taken.clone()));
    assert_eq!(store.get(OWNER + 1, "ready").unwrap(), None);
    assert!(store.list(OWNER + 1).unwrap().is_empty());
    let error = store.reserve(snapshot("id-2", "ready")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    // The name is free for someone else.
    drop(
        store
            .reserve(DiskSnapshot {
                owner: OWNER + 1,
                ..snapshot("id-3", "ready")
            })
            .unwrap(),
    );

    // A machine's own files outlive the snapshot.
    let machine = store.check_out(&taken, dir.path().join("machine")).unwrap();
    assert!(open(dir.path()).remove(&taken).unwrap());
    assert!(!store.remove(&taken).unwrap());
    assert_eq!(files(dir.path()), (0, 0));
    assert_eq!(fs::read(machine.disk()).unwrap(), b"id-1");
    let error = store
        .check_out(&taken, dir.path().join("late"))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(!dir.path().join("late").exists());
    drop(machine);
    assert!(!dir.path().join("machine").exists());
    take(&store, "id-4", "ready");
}

#[test]
fn a_snapshot_that_fails_frees_its_name_and_its_space() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let reserved = store.reserve(snapshot("id-1", "ready")).unwrap();
    fs::write(reserved.dir().join(DISK), "half").unwrap();
    assert!(store.taken(OWNER, "ready").unwrap());
    // Not there until it is complete.
    assert_eq!(store.get(OWNER, "ready").unwrap(), None);
    drop(reserved);
    assert_eq!(files(dir.path()), (0, 0));
    // Without the disk there is nothing to keep.
    let empty = store.reserve(snapshot("id-2", "ready")).unwrap();
    assert!(empty.commit().is_err());
    take(&store, "id-3", "ready");
}

/// What a process that is killed at each step leaves, and what the next one makes of it.
#[test]
fn an_interrupted_snapshot_or_deletion_leaves_nothing_half_done() {
    let dir = tempfile::tempdir().unwrap();
    let other = open(dir.path());
    let kept = take(&other, "kept", "kept");
    let dead = |id: &str, name: &str| {
        let row = snapshot(id, name);
        other
            .db
            .write(|tx| {
                tx.execute(
                    "INSERT INTO snapshots VALUES (?1, ?2, ?3, 'creating', 'm', '', '', '', 1, 1, 0, 0, 'gone')",
                    params![row.id, row.owner, row.name],
                )
                .map_err(sql)
            })
            .unwrap();
    };
    let put = |id: &str| {
        let files = dir.path().join("snapshots").join(id);
        fs::create_dir(&files).unwrap();
        fs::write(files.join(DISK), "disk").unwrap();
    };
    // Killed before the files were in place, and after that but before the row was ready.
    dead("early", "early");
    dead("late", "late");
    put("late");
    // Killed between the row and the files of a deletion.
    put("deleted");
    // Another live process is taking one right now.
    let running = other.reserve(snapshot("running", "running")).unwrap();
    fs::write(running.dir().join(DISK), "disk").unwrap();

    let store = open(dir.path());
    assert_eq!(store.list(OWNER).unwrap(), [kept]);
    assert!(!store.taken(OWNER, "early").unwrap());
    assert!(!store.taken(OWNER, "late").unwrap());
    assert!(store.taken(OWNER, "running").unwrap());
    assert_eq!(files(dir.path()), (1, 1));
    running.commit().unwrap();
    assert_eq!(store.list(OWNER).unwrap().len(), 2);
    assert_eq!(files(dir.path()), (2, 0));
}
