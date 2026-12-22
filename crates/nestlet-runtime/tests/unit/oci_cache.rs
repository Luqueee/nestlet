use super::*;
use std::sync::{Arc, Barrier};

/// A stand-in guest file beside `base`, created on first use.
fn guest(base: &Path) -> PathBuf {
    let path = base.with_extension("guest");
    if !path.exists() {
        fs::write(&path, b"guest").unwrap();
    }
    path
}

fn entry(
    root: &Path,
    base: &Path,
    digest: &str,
    limits: nestlet_images::MaterializeLimits,
) -> CacheEntry {
    CacheEntry::new(
        root,
        digest,
        base,
        limits,
        &[&guest(base)],
        GuestArch::Amd64,
        DiskFormat::Qcow2,
    )
    .unwrap()
}

#[test]
fn digest_does_not_consume_shared_descriptor_offset() {
    use std::io::{Read, Seek, SeekFrom};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("guest");
    fs::write(&path, b"guest contents").unwrap();
    let mut file = File::open(path).unwrap();
    file.seek(SeekFrom::Start(3)).unwrap();
    let first = digest_file(file.try_clone().unwrap()).unwrap();
    assert_eq!(first, digest_file(file.try_clone().unwrap()).unwrap());
    assert_eq!(file.stream_position().unwrap(), 3);
    let mut tail = String::new();
    file.read_to_string(&mut tail).unwrap();
    assert_eq!(tail, "st contents");
}

#[test]
fn key_and_checksum_record_are_stable() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let cache = entry(
        temp.path(),
        &base,
        "manifest",
        nestlet_images::MaterializeLimits::default(),
    );
    assert_eq!(
        cache.key,
        "8bdf533b3f025bcae3bf2d7f0fc97c5d1d2d6ff9bbc29253e50a83acb2d857ec"
    );
    let disk = temp.path().join("disk");
    fs::write(&disk, b"disk").unwrap();
    verify(
        &cache.key,
        &File::open(disk).unwrap(),
        "sha256-v1:7b50028e99390125e8c7d14213b86ee72c37dc7a86761c82ebafcea0715469dc",
    )
    .unwrap();
}
#[test]
fn key_follows_guest_input_content_not_its_path() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let limits = nestlet_images::MaterializeLimits::default();
    let key = |inputs: &[&Path]| {
        CacheEntry::new(
            temp.path(),
            "manifest",
            &base,
            limits,
            inputs,
            GuestArch::Amd64,
            DiskFormat::Qcow2,
        )
        .unwrap()
        .key
    };
    let (kernel, initramfs) = (temp.path().join("kernel"), temp.path().join("initramfs"));
    fs::write(&kernel, b"kernel-1").unwrap();
    fs::write(&initramfs, b"helper-1").unwrap();
    let original = key(&[&kernel, &initramfs]);
    assert_eq!(original, key(&[&kernel, &initramfs]));
    // The same bytes at another path give the same key.
    let copy = temp.path().join("kernel-copy");
    fs::copy(&kernel, &copy).unwrap();
    assert_eq!(original, key(&[&copy, &initramfs]));
    // A changed helper, a changed kernel, a swap, or a missing input all differ.
    fs::write(&initramfs, b"helper-2").unwrap();
    let changed_helper = key(&[&kernel, &initramfs]);
    assert_ne!(original, changed_helper);
    fs::write(&kernel, b"kernel-2").unwrap();
    assert_ne!(changed_helper, key(&[&kernel, &initramfs]));
    assert_ne!(key(&[&kernel, &initramfs]), key(&[&initramfs, &kernel]));
    assert_ne!(original, key(&[&kernel]));
}

#[test]
fn key_and_disk_name_follow_guest_architecture_and_disk_format() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let guest = guest(&base);
    let limits = nestlet_images::MaterializeLimits::default();
    let new = |arch, format| {
        CacheEntry::new(
            temp.path(),
            "manifest",
            &base,
            limits,
            &[&guest],
            arch,
            format,
        )
        .unwrap()
    };
    let qemu = new(GuestArch::Amd64, DiskFormat::Qcow2);
    let other_arch = new(GuestArch::Arm64, DiskFormat::Qcow2);
    let other_format = new(GuestArch::Amd64, DiskFormat::Raw);
    assert_ne!(qemu.key, other_arch.key);
    assert_ne!(qemu.key, other_format.key);
    assert_ne!(other_arch.key, other_format.key);
    assert_eq!(
        qemu.staged_disk(Path::new("/s")),
        Path::new("/s/disk.qcow2")
    );
    assert_eq!(
        other_format.staged_disk(Path::new("/s")),
        Path::new("/s/disk.raw")
    );
}

#[test]
fn guest_inputs_must_be_regular_files() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let real = temp.path().join("real");
    fs::write(&real, b"x").unwrap();
    let link = temp.path().join("link");
    symlink(&real, &link).unwrap();
    let limits = nestlet_images::MaterializeLimits::default();
    for input in [link.as_path(), &temp.path().join("missing"), temp.path()] {
        assert!(
            CacheEntry::new(
                temp.path(),
                "manifest",
                &base,
                limits,
                &[input],
                GuestArch::Amd64,
                DiskFormat::Qcow2
            )
            .is_err(),
            "{input:?}"
        );
    }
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
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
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
        0o700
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
}

#[test]
fn published_entry_is_removable_by_its_owner_and_legacy_read_only_entries_still_verify() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let cache = entry(temp.path(), &base, "manifest", Default::default());
    let stage = staged(&cache, b"disk");
    let disk = cache.publish(stage.path()).unwrap();
    let dir = disk.parent().unwrap().to_owned();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    assert_eq!(cache.lookup().unwrap(), Some(disk));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(cache.lookup().unwrap(), None);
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
}

/// What every host without fs-verity does, forced here where the kernel has it.
#[cfg(target_os = "linux")]
#[test]
fn without_fs_verity_entries_are_hash_verified_and_damage_is_never_repaired() {
    let _no_verity = verity::disabled::Guard::new();
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"base").unwrap();
    let cache = entry(temp.path(), &base, "manifest", Default::default());
    let disk = cache.publish(staged(&cache, b"disk").path()).unwrap();
    let record = fs::read_to_string(disk.with_file_name("checksum")).unwrap();
    assert!(record.starts_with("sha256-v1:"), "{record}");
    assert_eq!(cache.lookup().unwrap().as_deref(), Some(disk.as_path()));

    // The disk is writable only through its permissions: damage it and every
    // later lookup and publication refuses, leaving the entry as damaged.
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&disk, b"damaged").unwrap();
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o444)).unwrap();
    for _ in 0..2 {
        assert!(cache.lookup().is_err());
    }
    let other = staged(&cache, b"replacement");
    assert!(cache.publish(other.path()).is_err());
    assert_eq!(fs::read(&disk).unwrap(), b"damaged");
    fs::set_permissions(disk.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn keys_include_manifest_limits_and_base_content() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base");
    fs::write(&base, b"one").unwrap();
    let limits = nestlet_images::MaterializeLimits::default();
    let original = entry(temp.path(), &base, "manifest", limits);
    let changed_manifest = entry(temp.path(), &base, "other", limits);
    let changed_limits = entry(
        temp.path(),
        &base,
        "manifest",
        nestlet_images::MaterializeLimits {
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
