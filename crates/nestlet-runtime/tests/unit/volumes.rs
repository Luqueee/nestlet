use std::io::ErrorKind;
use std::path::PathBuf;

use super::*;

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
    let manifest = store.create("data", 32 * MIB).unwrap();
    assert_eq!((manifest.name.as_str(), manifest.bytes), ("data", 32 * MIB));
    let (opened, mounted) = store.open_volume("data", "").unwrap();
    assert_eq!(opened, manifest);
    assert!(!mounted);
    // The image is a sparse ext4 file of the requested size.
    let image = store.image("data");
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
    store.create("data", 32 * MIB).unwrap();
    assert_eq!(
        kind(store.create("data", 16 * MIB)),
        ErrorKind::AlreadyExists
    );
    for name in ["", ".hidden", "a/b", "../x", &"n".repeat(65)] {
        assert_eq!(
            kind(store.create(name, 16 * MIB)),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
    }
    assert_eq!(kind(store.create("tiny", 1024)), ErrorKind::InvalidInput);
    // Above the per-volume limit, and above the total quota (32 + 16 > 40).
    assert_eq!(kind(store.create("big", 65 * MIB)), ErrorKind::StorageFull);
    assert_eq!(kind(store.create("more", 16 * MIB)), ErrorKind::StorageFull);
    let mut files: Vec<_> = fs::read_dir(&store.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, [".lock", "data.img", "data.json"]);
    assert_eq!(kind(store.open_volume("absent", "")), ErrorKind::NotFound);
}

#[test]
fn a_volume_has_one_owner_until_it_is_released() {
    let dir = Dir::new("owner");
    let store = store(&dir, 256 * MIB);
    store.create("data", 16 * MIB).unwrap();
    let owner = store.lease("data", "").unwrap();
    assert_eq!(kind(store.lease("data", "")), ErrorKind::ResourceBusy);
    assert!(
        store.open_volume("data", "").unwrap().1,
        "mounted is not reported"
    );
    let error = store.remove("data", "").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResourceBusy);
    assert_eq!(error.to_string(), "volume in use: data");
    let (reason, metadata) = crate::host_grpc::reason::details(&crate::host_grpc::reason::from_io(
        tonic::Code::FailedPrecondition,
        &error,
    ))
    .unwrap();
    assert_eq!(reason, "volume_in_use");
    assert_eq!(metadata["volume"], "data");
    assert!(store.image("data").exists(), "data removed while owned");
    drop(owner);
    assert!(!store.open_volume("data", "").unwrap().1);
    let again = store.lease("data", "").unwrap();
    drop(again);
    store.remove("data", "").unwrap();
    assert_eq!(kind(store.open_volume("data", "")), ErrorKind::NotFound);
    assert_eq!(kind(store.lease("data", "")), ErrorKind::NotFound);
    assert_eq!(kind(store.remove("data", "")), ErrorKind::NotFound);
    // The space is free again.
    store.create("next", 64 * MIB).unwrap();
}

#[test]
fn data_survives_a_new_store_and_unfinished_creations_are_swept() {
    let dir = Dir::new("reopen");
    let store = store(&dir, 256 * MIB);
    store.create("data", 16 * MIB).unwrap();
    fs::write(store.root.join(".create-half.img"), b"partial").unwrap();
    drop(store);
    let store = self::store(&dir, 256 * MIB);
    assert!(store.open_volume("data", "").is_ok());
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
    store.create("data", 16 * MIB).unwrap();
    // Another process owns it, as a host that died holding a machine would have.
    let mut owner = std::process::Command::new("sh")
        .args(["-c", "exec 3<\"$1\"; flock -x 3; exec sleep 60", "sh"])
        .arg(store.image("data"))
        .spawn()
        .unwrap();
    let held = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        store
            .lease("data", "")
            .is_err_and(|e| e.kind() == ErrorKind::ResourceBusy)
    });
    assert!(held, "the other process never took the lock");
    owner.kill().unwrap();
    owner.wait().unwrap();
    store
        .lease("data", "")
        .expect("the lock outlived its owner");
}

#[test]
fn opening_a_store_while_another_host_creates_leaves_its_unfinished_files_alone() {
    let dir = Dir::new("shared-open");
    let creating = store(&dir, 256 * MIB);
    creating.create("data", 16 * MIB).unwrap();
    // A creation in progress holds the lock and has a temporary file.
    let _guard = creating.guard().unwrap();
    fs::write(creating.root.join(".create-live.img"), b"mkfs running").unwrap();
    let other = store(&dir, 256 * MIB);
    assert!(creating.root.join(".create-live.img").is_file());
    assert_eq!(other.manifest("data").unwrap().bytes, 16 * MIB);
    drop(_guard);
    // A concurrent fork may briefly retain the lock after this thread drops it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while creating.root.join(".create-live.img").exists() {
        let _ = store(&dir, 256 * MIB);
        assert!(
            std::time::Instant::now() < deadline,
            "stale creation was not swept"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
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
                    host.create("data", 16 * MIB)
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
    assert_eq!(host.manifest("data").unwrap(), *created[0]);
    assert_eq!(fs::metadata(host.image("data")).unwrap().len(), 16 * MIB);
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
    let manifest = first.create("data", 16 * MIB).unwrap();
    let lease = first.lease("data", &manifest.id).unwrap();
    assert_eq!(kind(second.lease("data", "")), ErrorKind::ResourceBusy);
    assert_eq!(kind(second.remove("data", "")), ErrorKind::ResourceBusy);
    assert!(second.open_volume("data", "").unwrap().1);
    drop(lease);
    // Removed and created again through the other store: the old handle is stale.
    second.remove("data", &manifest.id).unwrap();
    let again = second.create("data", 16 * MIB).unwrap();
    assert_ne!(again.id, manifest.id);
    assert_eq!(kind(first.lease("data", &manifest.id)), ErrorKind::NotFound);
    first.lease("data", &again.id).unwrap();
}
