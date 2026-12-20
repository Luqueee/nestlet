use std::io::ErrorKind;
use std::path::PathBuf;

use super::*;

fn uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// The file stem of a volume `uid()` created.
fn stem(name: &str) -> String {
    new_stem(uid(), name)
}

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("nestlet-volumes-{tag}-{}", std::process::id()));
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

const MIB: u64 = 1 << 20;

fn store(dir: &Dir, total: u64) -> VolumeStore {
    VolumeStore::open(
        &dir.0,
        VolumeLimits {
            max_volume_bytes: 64 * MIB,
            total_bytes: total,
            per_owner_bytes: None,
        },
    )
    .unwrap()
}

fn kind<T: std::fmt::Debug>(result: io::Result<T>) -> ErrorKind {
    result.unwrap_err().kind()
}

#[test]
fn a_volume_is_created_formatted_and_reported() {
    let dir = Dir::new("create");
    let store = store(&dir, 256 * MIB);
    let manifest = store.create(uid(), "data", 32 * MIB).unwrap();
    assert_eq!((manifest.name.as_str(), manifest.bytes), ("data", 32 * MIB));
    let (opened, mounted) = store.open_volume(uid(), "data", "").unwrap();
    assert_eq!(opened, manifest);
    assert!(!mounted);
    // The image is a sparse ext4 file of the requested size.
    let image = store.image(&stem("data"));
    assert_eq!(fs::metadata(&image).unwrap().len(), 32 * MIB);
    let magic = {
        use std::os::unix::fs::FileExt;
        let mut bytes = [0u8; 2];
        File::open(&image)
            .unwrap()
            .read_exact_at(&mut bytes, 1024 + 56)
            .unwrap();
        bytes
    };
    assert_eq!(magic, [0x53, 0xEF], "no ext4 superblock");
}

#[test]
fn bad_names_sizes_and_duplicates_create_nothing() {
    let dir = Dir::new("rejects");
    let store = store(&dir, 40 * MIB);
    store.create(uid(), "data", 32 * MIB).unwrap();
    assert_eq!(
        kind(store.create(uid(), "data", 16 * MIB)),
        ErrorKind::AlreadyExists
    );
    for name in ["", ".hidden", "a/b", "../x", &"n".repeat(65)] {
        assert_eq!(
            kind(store.create(uid(), name, 16 * MIB)),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
    }
    assert_eq!(
        kind(store.create(uid(), "tiny", 1024)),
        ErrorKind::InvalidInput
    );
    // Above the per-volume limit, and above the total quota (32 + 16 > 40).
    assert_eq!(
        kind(store.create(uid(), "big", 65 * MIB)),
        ErrorKind::StorageFull
    );
    assert_eq!(
        kind(store.create(uid(), "more", 16 * MIB)),
        ErrorKind::StorageFull
    );
    let mut files: Vec<_> = fs::read_dir(&store.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, [format!("{}.img", stem("data"))]);
    assert_eq!(
        kind(store.open_volume(uid(), "absent", "")),
        ErrorKind::NotFound
    );
}

#[test]
fn a_volume_has_one_owner_until_it_is_released() {
    let dir = Dir::new("owner");
    let store = store(&dir, 256 * MIB);
    store.create(uid(), "data", 16 * MIB).unwrap();
    let owner = store.lease(uid(), "data", "").unwrap();
    assert_eq!(
        kind(store.lease(uid(), "data", "")),
        ErrorKind::ResourceBusy
    );
    assert!(
        store.open_volume(uid(), "data", "").unwrap().1,
        "mounted is not reported"
    );
    let error = store.remove(uid(), "data", "").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResourceBusy);
    assert_eq!(error.to_string(), "volume in use: data");
    let (reason, metadata) = crate::host_grpc::reason::details(&crate::host_grpc::reason::from_io(
        tonic::Code::FailedPrecondition,
        &error,
    ))
    .unwrap();
    assert_eq!(reason, "volume_in_use");
    assert_eq!(metadata["volume"], "data");
    assert!(
        store.image(&stem("data")).exists(),
        "data removed while owned"
    );
    drop(owner);
    assert!(!store.open_volume(uid(), "data", "").unwrap().1);
    let again = store.lease(uid(), "data", "").unwrap();
    drop(again);
    store.remove(uid(), "data", "").unwrap();
    assert_eq!(
        kind(store.open_volume(uid(), "data", "")),
        ErrorKind::NotFound
    );
    assert_eq!(kind(store.lease(uid(), "data", "")), ErrorKind::NotFound);
    assert_eq!(kind(store.remove(uid(), "data", "")), ErrorKind::NotFound);
    // The space is free again.
    store.create(uid(), "next", 64 * MIB).unwrap();
}

#[test]
fn data_survives_a_new_store_and_unfinished_creations_are_swept() {
    let dir = Dir::new("reopen");
    let store = store(&dir, 256 * MIB);
    store.create(uid(), "data", 16 * MIB).unwrap();
    fs::write(store.root.join(".create-half.img"), b"partial").unwrap();
    drop(store);
    let store = self::store(&dir, 256 * MIB);
    assert!(store.open_volume(uid(), "data", "").is_ok());
    assert!(!store.root.join(".create-half.img").exists());
}

#[test]
fn mount_paths_are_absolute_normalized_and_disjoint() {
    assert!(check_mount_paths(["/data", "/var/lib/db", "/mnt/a.b-c_d"]).is_ok());
    assert!(check_mount_paths(["/data", "/data2"]).is_ok());
    for bad in [
        "",
        "data",
        "./data",
        "/",
        "/data/",
        "//data",
        "/a//b",
        "/a/./b",
        "/a/../b",
        "/..",
        "/da ta",
        "/dat\u{e1}",
        "/it's",
        &format!("/{}", "x".repeat(255)),
    ] {
        assert!(check_mount_paths([bad]).is_err(), "{bad:?} accepted");
    }
    for pair in [
        ["/data", "/data"],
        ["/data", "/data/sub"],
        ["/data/sub", "/data"],
    ] {
        assert!(check_mount_paths(pair).is_err(), "{pair:?} accepted");
    }
}

#[test]
fn a_crashed_owner_does_not_keep_the_volume_locked() {
    let dir = Dir::new("crash");
    let store = store(&dir, 256 * MIB);
    store.create(uid(), "data", 16 * MIB).unwrap();
    // Another process owns it, as a host that died holding a machine would have.
    let mut owner = std::process::Command::new("sh")
        .args(["-c", "exec 3<\"$1\"; flock -x 3; exec sleep 60", "sh"])
        .arg(store.image(&stem("data")))
        .spawn()
        .unwrap();
    let held = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        store
            .lease(uid(), "data", "")
            .is_err_and(|e| e.kind() == ErrorKind::ResourceBusy)
    });
    assert!(held, "the other process never took the lock");
    owner.kill().unwrap();
    owner.wait().unwrap();
    store
        .lease(uid(), "data", "")
        .expect("the lock outlived its owner");
}

/// Put a row in the registry as a host that stopped at that point would have left it.
fn insert(store: &VolumeStore, name: &str, state: &str, creator: Option<(u32, u64)>) {
    store
        .db
        .write(|tx| {
            tx.execute(
                "INSERT INTO volumes
                     (name, id, bytes, state, owner_uid, created_at, creator_pid, creator_start,
                      stem)
                 VALUES (?1, 'id', ?2, ?3, 0, 0, ?4, ?5, ?1)",
                params![
                    name,
                    16 * MIB as i64,
                    state,
                    creator.map(|c| c.0),
                    creator.map(|c| c.1 as i64)
                ],
            )
            .map_err(sql)
            .map(|_| ())
        })
        .unwrap();
}

fn dead_process() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn row_exists(store: &VolumeStore, name: &str) -> bool {
    store
        .db
        .read(|conn| {
            conn.query_row("SELECT 1 FROM volumes WHERE name = ?1", [name], |_| Ok(()))
                .optional()
                .map_err(sql)
        })
        .unwrap()
        .is_some()
}

#[test]
fn opening_a_store_while_another_host_creates_leaves_its_unfinished_files_alone() {
    let dir = Dir::new("shared-open");
    let creating = store(&dir, 256 * MIB);
    creating.create(uid(), "data", 16 * MIB).unwrap();
    // A creation in progress: a row owned by a live process, and its temporary file.
    let me = std::process::id();
    insert(
        &creating,
        "live",
        "creating",
        Some((me, process_start(me).unwrap())),
    );
    fs::write(creating.root.join(".create-live.img"), b"mkfs running").unwrap();
    let other = store(&dir, 256 * MIB);
    assert!(creating.root.join(".create-live.img").is_file());
    assert!(row_exists(&other, "live"));
    assert_eq!(other.manifest(uid(), "data").unwrap().bytes, 16 * MIB);
}

#[test]
fn a_creation_whose_host_was_killed_is_removed_and_the_name_can_be_used_again() {
    let dir = Dir::new("dead-creator");
    let first = store(&dir, 256 * MIB);
    // Killed after the row and the temporary file, and another after linking the image.
    let dead = Some((dead_process(), 1));
    insert(&first, "half", "creating", dead);
    fs::write(first.temporary("half"), b"partial").unwrap();
    insert(&first, "linked", "creating", dead);
    fs::write(first.image("linked"), b"partial").unwrap();
    let second = store(&dir, 256 * MIB);
    for name in ["half", "linked"] {
        assert!(!row_exists(&second, name), "{name}");
        assert!(!second.temporary(name).exists() && !second.image(name).exists());
        assert_eq!(
            kind(second.open_volume(uid(), name, "")),
            ErrorKind::NotFound
        );
    }
    second.create(uid(), "half", 16 * MIB).unwrap();
    // The same, found by a create instead of an open.
    insert(&second, "later", "creating", dead);
    second.create(uid(), "later", 16 * MIB).unwrap();
}

#[test]
fn a_removal_that_was_interrupted_is_finished_by_the_next_host() {
    let dir = Dir::new("half-removed");
    let first = store(&dir, 256 * MIB);
    first.create(uid(), "data", 16 * MIB).unwrap();
    first.create(uid(), "gone", 16 * MIB).unwrap();
    first
        .db
        .write(|tx| {
            tx.execute("UPDATE volumes SET state = 'removing'", [])
                .map_err(sql)
                .map(|_| ())
        })
        .unwrap();
    // One image was already deleted when the host died; the other still holds a machine.
    fs::remove_file(first.image(&stem("gone"))).unwrap();
    let held = File::open(first.image(&stem("data"))).unwrap();
    let lock = try_lock(held).unwrap().unwrap();
    let second = store(&dir, 256 * MIB);
    assert!(!row_exists(&second, "gone"));
    assert!(row_exists(&second, "data") && second.image(&stem("data")).exists());
    assert_eq!(
        kind(second.open_volume(uid(), "data", "")),
        ErrorKind::NotFound
    );
    drop(lock);
    let third = store(&dir, 256 * MIB);
    assert!(!row_exists(&third, "data") && !third.image(&stem("data")).exists());
}

#[test]
fn an_image_without_a_registry_entry_is_never_deleted_or_replaced() {
    let dir = Dir::new("orphan");
    let first = store(&dir, 256 * MIB);
    fs::write(first.image(&stem("old")), b"user data").unwrap();
    let second = store(&dir, 256 * MIB);
    assert_eq!(
        kind(second.create(uid(), "old", 16 * MIB)),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(second.image(&stem("old"))).unwrap(), b"user data");
    assert!(!row_exists(&second, "old"));
}

#[test]
fn hosts_filling_the_quota_together_never_exceed_it() {
    let dir = Dir::new("quota-race");
    let barrier = std::sync::Barrier::new(2);
    let results: Vec<io::Result<VolumeManifest>> = std::thread::scope(|scope| {
        let handles: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|name| {
                let (dir, barrier) = (&dir, &barrier);
                scope.spawn(move || {
                    let host = store(dir, 40 * MIB);
                    barrier.wait();
                    host.create(uid(), name, 32 * MIB)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| e.kind() == ErrorKind::StorageFull)
    );
}

#[test]
fn two_hosts_creating_the_same_volume_get_one_volume_and_one_refusal() {
    let dir = Dir::new("shared-create");
    let barrier = std::sync::Barrier::new(2);
    let results: Vec<io::Result<VolumeManifest>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let host = store(&dir, 256 * MIB);
                    barrier.wait();
                    host.create(uid(), "data", 16 * MIB)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let created: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    assert_eq!(created.len(), 1, "{results:?}");
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| e.kind() == ErrorKind::AlreadyExists)
    );
    let host = store(&dir, 256 * MIB);
    assert_eq!(host.manifest(uid(), "data").unwrap(), *created[0]);
    assert_eq!(
        fs::metadata(host.image(&stem("data"))).unwrap().len(),
        16 * MIB
    );
    let leftovers = fs::read_dir(&host.root)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".create-"))
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn a_volume_owned_through_one_store_cannot_be_leased_or_removed_through_another() {
    let dir = Dir::new("shared-owner");
    let (first, second) = (store(&dir, 256 * MIB), store(&dir, 256 * MIB));
    let manifest = first.create(uid(), "data", 16 * MIB).unwrap();
    let lease = first.lease(uid(), "data", &manifest.id).unwrap();
    assert_eq!(
        kind(second.lease(uid(), "data", "")),
        ErrorKind::ResourceBusy
    );
    assert_eq!(
        kind(second.remove(uid(), "data", "")),
        ErrorKind::ResourceBusy
    );
    assert!(second.open_volume(uid(), "data", "").unwrap().1);
    drop(lease);
    // Removed and created again through the other store: the old handle is stale.
    second.remove(uid(), "data", &manifest.id).unwrap();
    let again = second.create(uid(), "data", 16 * MIB).unwrap();
    assert_ne!(again.id, manifest.id);
    assert_eq!(
        kind(first.lease(uid(), "data", &manifest.id)),
        ErrorKind::NotFound
    );
    first.lease(uid(), "data", &again.id).unwrap();
}

#[test]
fn users_have_volumes_of_their_own_under_one_name() {
    let dir = Dir::new("owners");
    let store = store(&dir, 256 * MIB);
    let first = store.create(1000, "data", 16 * MIB).unwrap();
    let second = store.create(1001, "data", 16 * MIB).unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(store.manifest(1000, "data").unwrap().id, first.id);
    // Another user's volume is as unknown as one that was never created.
    assert_eq!(kind(store.manifest(1002, "data")), ErrorKind::NotFound);
    assert_eq!(
        kind(store.open_volume(1002, "data", "")),
        ErrorKind::NotFound
    );
    assert_eq!(kind(store.lease(1002, "data", "")), ErrorKind::NotFound);
    assert_eq!(kind(store.remove(1002, "data", "")), ErrorKind::NotFound);
    store.remove(1000, "data", "").unwrap();
    assert_eq!(store.manifest(1001, "data").unwrap().id, second.id);
}

#[test]
fn a_per_user_quota_counts_only_that_users_volumes() {
    let dir = Dir::new("per-owner");
    let store = VolumeStore::open(
        &dir.0,
        VolumeLimits {
            max_volume_bytes: 64 * MIB,
            total_bytes: 256 * MIB,
            per_owner_bytes: Some(32 * MIB),
        },
    )
    .unwrap();
    store.create(1000, "a", 32 * MIB).unwrap();
    assert_eq!(
        kind(store.create(1000, "b", 16 * MIB)),
        ErrorKind::StorageFull
    );
    store.create(1001, "a", 32 * MIB).unwrap();
}
