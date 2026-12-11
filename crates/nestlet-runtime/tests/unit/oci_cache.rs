use super::*;
use std::sync::{Arc, Barrier};

fn entry(root: &Path, base: &Path, digest: &str, limits: crate::MaterializeLimits) -> CacheEntry {
    CacheEntry::new(root, digest, base, limits).unwrap()
}

fn staged(cache: &CacheEntry, data: &[u8]) -> tempfile::TempDir {
    let dir = cache.stage().unwrap();
    assert_eq!(dir.path().parent(), Some(cache.root.as_path()));
    fs::write(dir.path().join("disk.qcow2"), data).unwrap();
    dir
}

fn replace_record(dir: &Path, content: &str) {
    let record = dir.join("checksum");
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(&record).unwrap();
    fs::write(&record, content).unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
}

#[test]
fn concurrent_publish_uses_one_valid_winner_and_keeps_loser_removable() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let cache = entry(temp.path(), &base, "sha256:manifest", Default::default());
    let first = staged(&cache, b"first");
    let second = staged(&cache, b"second");
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = [first.path().to_owned(), second.path().to_owned()]
        .into_iter()
        .map(|stage| {
            let cache = entry(temp.path(), &base, "sha256:manifest", Default::default());
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                cache.publish(&stage).unwrap()
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_eq!(results[0], results[1]);
    assert!(matches!(
        fs::read(&results[0]).unwrap().as_slice(),
        b"first" | b"second"
    ));
    assert_eq!(
        results[0].metadata().unwrap().permissions().mode() & 0o7777,
        0o444
    );
    assert_eq!(
        results[0]
            .parent()
            .unwrap()
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o555
    );
    let loser = if first.path().exists() {
        first.path()
    } else {
        second.path()
    };
    assert_eq!(
        loser.metadata().unwrap().permissions().mode() & 0o200,
        0o200
    );
    fs::remove_dir_all(loser).unwrap();
    fs::set_permissions(
        results[0].parent().unwrap(),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}

#[test]
fn corruption_and_preexisting_entries_are_never_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let cache = entry(temp.path(), &base, "manifest", Default::default());
    let stage = staged(&cache, b"disk");
    let disk = cache.publish(stage.path()).unwrap();
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o644)).unwrap();
    if fs::write(&disk, b"changed").is_err() {
        // A sealed disk refuses the write, so corrupt its record instead.
        replace_record(disk.parent().unwrap(), &format!("verity-v1:{:064}", 0));
    }
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o444)).unwrap();
    let damaged = fs::read(&disk).unwrap();
    assert!(cache.lookup().is_err());
    let other = staged(&cache, b"replacement");
    assert!(cache.publish(other.path()).is_err());
    assert_eq!(fs::read(&disk).unwrap(), damaged);
    assert_eq!(
        other.path().metadata().unwrap().permissions().mode() & 0o200,
        0o200
    );
    fs::set_permissions(disk.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn keys_include_manifest_limits_and_base_content() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"one").unwrap();
    let limits = crate::MaterializeLimits::default();
    let original = entry(temp.path(), &base, "manifest", limits);
    let changed_manifest = entry(temp.path(), &base, "other", limits);
    let changed_limits = entry(
        temp.path(),
        &base,
        "manifest",
        crate::MaterializeLimits {
            entries: limits.entries + 1,
            ..limits
        },
    );
    fs::write(&base, b"two").unwrap();
    let changed_base = entry(temp.path(), &base, "manifest", limits);
    let stage = staged(&original, b"disk");
    original.publish(stage.path()).unwrap();
    assert!(original.lookup().unwrap().is_some());
    for different in [changed_manifest, changed_limits, changed_base] {
        assert!(different.lookup().unwrap().is_none());
    }
    fs::set_permissions(
        temp.path().join(&original.key),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}

#[test]
fn rejects_symlinks_and_writable_cache_files() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let cache = entry(temp.path(), &base, "manifest", Default::default());
    let stage = staged(&cache, b"disk");
    let disk = cache.publish(stage.path()).unwrap();
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(cache.lookup().is_err());
    let parent = disk.parent().unwrap();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(&disk).unwrap();
    symlink(&base, &disk).unwrap();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o555)).unwrap();
    assert!(cache.lookup().is_err());
    fs::set_permissions(parent, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn records_match_the_disk_seal_and_reject_unknown_formats() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let cache = entry(temp.path(), &base, "manifest", Default::default());
    let stage = staged(&cache, b"disk");
    let disk = cache.publish(stage.path()).unwrap();
    let dir = disk.parent().unwrap().to_owned();
    let record = dir.join("checksum");
    let stored = fs::read_to_string(&record).unwrap();
    if stored.starts_with("verity-v1:") {
        // The kernel refuses writes to a sealed file even for its owner.
        fs::set_permissions(&disk, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(fs::OpenOptions::new().append(true).open(&disk).is_err());
        fs::set_permissions(&disk, fs::Permissions::from_mode(0o444)).unwrap();
    } else {
        assert!(stored.starts_with("sha256-v1:"), "{stored}");
    }
    assert!(cache.lookup().unwrap().is_some());
    replace_record(&dir, "bogus:00");
    assert!(cache.lookup().is_err());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
}
