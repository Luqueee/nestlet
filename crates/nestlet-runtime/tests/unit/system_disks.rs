use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nestlet-store-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A file with a real qcow2 header naming `backing`; enough for the store's own checks.
fn qcow2(path: &Path, backing: Option<&Path>, payload: &str) {
    let mut bytes = vec![0u8; 104];
    bytes[..4].copy_from_slice(b"QFI\xfb");
    if let Some(backing) = backing {
        let name = backing.to_str().unwrap().as_bytes();
        bytes[8..16].copy_from_slice(&104u64.to_be_bytes());
        bytes[16..20].copy_from_slice(&(name.len() as u32).to_be_bytes());
        bytes.extend_from_slice(name);
    }
    bytes.extend_from_slice(payload.as_bytes());
    fs::write(path, bytes).unwrap();
}

fn store() -> (Dir, SystemDiskStore) {
    let dir = Dir::new();
    let store = SystemDiskStore::open(&dir.0.join("store")).unwrap();
    (dir, store)
}

fn base(dir: &Dir, store: &SystemDiskStore, id: &str, role: &str) {
    let source = dir.0.join(format!("{id}.src"));
    qcow2(&source, None, id);
    store.import_base(id, role, &source).unwrap();
}

/// Publish a child of `parent` the way `adopt` does after the backend check.
fn child(store: &SystemDiskStore, id: &str, parent: &str, payload: &str) {
    let staging = store.staging_path(id);
    qcow2(&staging, Some(&store.disk_path(parent)), payload);
    store.finish(&staging, id, Some(parent), "node-a").unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn embedded_import_publication_capacity_errors_are_resource_exhausted() {
    for errno in [libc::ENOSPC, libc::EDQUOT] {
        let status = crate::host_grpc::machines::status_of(io::Error::from_raw_os_error(errno));
        assert_eq!(status.code(), tonic::Code::ResourceExhausted);
    }
}

#[cfg(target_os = "linux")]
#[test]
#[allow(clippy::result_large_err)]
fn embedded_import_cancelled_before_copy_does_not_publish() {
    let (dir, store) = store();
    let source = dir.0.join("source");
    qcow2(&source, None, "data");
    let backend = crate::QemuBackend::new("qemu-system-x86_64".into(), "qemu-img".into());
    let result = store.import_embedded(
        File::open(&source).unwrap(),
        "base",
        "node-a",
        &backend,
        &|| true,
        &mut |_| panic!("cancelled import must not publish"),
    );
    assert_eq!(result.unwrap_err().code(), tonic::Code::Cancelled);
    assert!(!store.manifest_path("base").exists());
    assert_eq!(fs::read_dir(&store.staging.dir).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
#[test]
#[allow(clippy::result_large_err)]
fn embedded_import_cancelled_after_copy_starts_cleans_staging() {
    use std::sync::atomic::AtomicUsize;
    let (dir, store) = store();
    let source = dir.0.join("large");
    let file = File::create(&source).unwrap();
    file.set_len(2 << 20).unwrap();
    drop(file);
    let original = fs::read(&source).unwrap();
    let calls = AtomicUsize::new(0);
    let backend = crate::QemuBackend::new("qemu-system-x86_64".into(), "qemu-img".into());
    let result = store.import_embedded(
        File::open(&source).unwrap(),
        "base",
        "node-a",
        &backend,
        &|| calls.fetch_add(1, Ordering::Relaxed) != 0,
        &mut |_| panic!("cancelled import must not publish"),
    );
    assert_eq!(result.unwrap_err().code(), tonic::Code::Cancelled);
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert!(!store.manifest_path("base").exists());
    assert_eq!(fs::read_dir(&store.staging.dir).unwrap().count(), 0);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[cfg(target_os = "linux")]
#[test]
#[allow(clippy::result_large_err)]
fn embedded_import_exhausted_storage_cleans_staging() {
    let dir = Dir::new();
    let source = dir.0.join("large");
    let file = File::create(&source).unwrap();
    file.set_len(2 << 20).unwrap();
    drop(file);
    let original = fs::read(&source).unwrap();
    let storage = Arc::new(crate::RuntimeStorage::new(1 << 20).unwrap());
    let store = SystemDiskStore::open_volatile(&storage).unwrap();
    let backend = crate::QemuBackend::new("qemu-system-x86_64".into(), "qemu-img".into());
    let result = store.import_embedded(
        File::open(&source).unwrap(),
        "base",
        "node-a",
        &backend,
        &|| false,
        &mut |_| panic!("exhausted import must not publish"),
    );
    assert_eq!(result.unwrap_err().code(), tonic::Code::ResourceExhausted);
    assert!(!store.manifest_path("base").exists());
    assert_eq!(fs::read_dir(&store.staging.dir).unwrap().count(), 0);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires qemu-img"]
#[allow(clippy::result_large_err)]
fn embedded_import_validates_and_copies_without_changing_source() {
    use std::io::{Seek, SeekFrom};
    let (dir, store) = store();
    let source = dir.0.join("source.qcow2");
    assert!(
        std::process::Command::new("qemu-img")
            .args(["create", "-f", "qcow2"])
            .arg(&source)
            .arg("1M")
            .status()
            .unwrap()
            .success()
    );
    let original = fs::read(&source).unwrap();
    let backend = crate::QemuBackend::new("qemu-system-x86_64".into(), "qemu-img".into());
    let mut file = File::open(&source).unwrap();
    file.seek(SeekFrom::Start(7)).unwrap();
    let run = |file: File, id: &str| {
        store.import_embedded(file, id, "node-a", &backend, &|| false, &mut |publish| {
            let manifest = publish().map_err(crate::host_grpc::machines::status_of)?;
            Ok(manifest.id.into_bytes())
        })
    };
    assert_eq!(run(file.try_clone().unwrap(), "base").unwrap(), b"base");
    assert_eq!(file.stream_position().unwrap(), 7);
    assert_eq!(
        run(File::open(&source).unwrap(), "base")
            .unwrap_err()
            .code(),
        tonic::Code::AlreadyExists
    );
    fs::write(&source, b"changed").unwrap();
    assert_eq!(
        run(File::open(&source).unwrap(), "base")
            .unwrap_err()
            .code(),
        tonic::Code::AlreadyExists
    );
    assert_eq!(fs::read(store.verify("base").unwrap()).unwrap(), original);
    assert!(run(File::open(&source).unwrap(), "broken").is_err());
    let backing = dir.0.join("backing");
    qcow2(&backing, Some(Path::new("/outside")), "data");
    assert!(run(File::open(backing).unwrap(), "backed").is_err());
    assert!(!store.manifest_path("broken").exists());
    assert!(!store.manifest_path("backed").exists());
    let external = dir.0.join("external");
    let mut image = original;
    image[79] |= 4;
    fs::write(&external, image).unwrap();
    assert!(run(File::open(external).unwrap(), "external").is_err());
    assert!(!store.manifest_path("external").exists());
}

#[test]
fn a_base_is_published_read_only_and_alteration_is_detected() {
    let (dir, store) = store();
    base(&dir, &store, "debian", "node-a");
    let path = store.verify("debian").unwrap();
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o222, 0);
    assert!(
        store
            .import_base("debian", "node-a", &dir.0.join("debian.src"))
            .is_err()
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&path, b"QFI\xfb tampered").unwrap();
    assert!(
        store
            .verify("debian")
            .unwrap_err()
            .to_string()
            .contains("altered")
    );
}

#[test]
fn a_chain_is_verified_through_every_parent() {
    let (dir, store) = store();
    base(&dir, &store, "base", "node-a");
    child(&store, "one", "base", "1");
    child(&store, "two", "one", "2");
    assert_eq!(store.verify("two").unwrap(), store.disk_path("two"));
    // Altering an ancestor invalidates every descendant.
    let ancestor = store.disk_path("base");
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&ancestor, b"QFI\xfb other").unwrap();
    assert!(
        store
            .verify("two")
            .unwrap_err()
            .to_string()
            .contains("base was altered")
    );
}

#[test]
fn a_disk_backed_by_the_wrong_file_is_rejected() {
    let (dir, store) = store();
    base(&dir, &store, "base", "node-a");
    base(&dir, &store, "other", "node-a");
    let staging = store.staging_path("liar");
    qcow2(&staging, Some(&store.disk_path("other")), "x");
    store
        .finish(&staging, "liar", Some("base"), "node-a")
        .unwrap();
    assert!(
        store
            .verify("liar")
            .unwrap_err()
            .to_string()
            .contains("not by parent base")
    );
    // A base that claims a backing file disagrees with its manifest.
    let staging = store.staging_path("fake-base");
    qcow2(&staging, Some(&store.disk_path("base")), "x");
    store.finish(&staging, "fake-base", None, "node-a").unwrap();
    assert!(store.verify("fake-base").is_err());
}

#[test]
fn chains_deeper_than_eight_images_are_rejected() {
    let (dir, store) = store();
    base(&dir, &store, "g0", "node-a");
    for n in 1..=8 {
        child(&store, &format!("g{n}"), &format!("g{}", n - 1), "x");
    }
    assert!(store.verify("g7").is_ok());
    assert!(
        store
            .verify("g8")
            .unwrap_err()
            .to_string()
            .contains("deeper")
    );
}

#[test]
fn referenced_or_running_generations_cannot_be_removed() {
    let (dir, store) = store();
    base(&dir, &store, "base", "node-a");
    child(&store, "one", "base", "1");
    let error = store.remove("base").unwrap_err().to_string();
    assert!(error.contains("parent of one"), "{error}");

    store
        .publish_stage("web", BTreeMap::from([("node-a".into(), "one".into())]))
        .unwrap();
    assert!(
        store
            .remove("one")
            .unwrap_err()
            .to_string()
            .contains("stage web generation 1")
    );

    child(&store, "two", "one", "2");
    let lease = store.lease("two").unwrap();
    assert!(
        store
            .remove("two")
            .unwrap_err()
            .to_string()
            .contains("running machine")
    );
    drop(lease);
    store.remove("two").unwrap();
    assert!(!store.disk_path("two").exists() && store.manifest("two").is_err());
    assert!(store.verify("one").is_ok(), "ancestors are untouched");
}

#[test]
fn stages_are_generations_and_a_bad_pair_publishes_nothing() {
    let (dir, store) = store();
    base(&dir, &store, "a0", "node-a");
    base(&dir, &store, "b0", "node-b");
    let pair = |a: &str, b: &str| {
        BTreeMap::from([
            ("node-a".to_owned(), a.to_owned()),
            ("node-b".to_owned(), b.to_owned()),
        ])
    };
    let first = store.publish_stage("web", pair("a0", "b0")).unwrap();
    assert_eq!(first.generation, 1);

    // The second node's generation is missing: the pair is refused as a whole.
    assert!(store.publish_stage("web", pair("a0", "b-missing")).is_err());
    // A disk offered for the wrong role is refused.
    assert!(store.publish_stage("web", pair("b0", "a0")).is_err());
    assert_eq!(store.stage("web", None).unwrap(), first);

    let staging = store.staging_path("a1");
    qcow2(&staging, Some(&store.disk_path("a0")), "1");
    store.finish(&staging, "a1", Some("a0"), "node-a").unwrap();
    let second = store.publish_stage("web", pair("a1", "b0")).unwrap();
    assert_eq!(second.generation, 2);
    assert_eq!(store.stage("web", None).unwrap(), second);
    assert_eq!(
        store.stage("web", Some(1)).unwrap(),
        first,
        "rollback target stays selectable"
    );
    assert!(store.stage("web", Some(3)).is_err());
}

#[test]
fn names_cannot_escape_the_store() {
    let (_dir, store) = store();
    for bad in ["", ".hidden", "../x", "a/b", "a b", &"x".repeat(65)] {
        assert!(store.manifest(bad).is_err(), "{bad:?}");
        assert!(store.publish_stage(bad, BTreeMap::new()).is_err());
    }
}

#[test]
fn two_stores_opened_together_and_one_opened_during_use_keep_each_others_staging() {
    let (dir, first) = store();
    let staging = first.staging_path("work");
    fs::write(&staging, b"overlay").unwrap();
    let second = SystemDiskStore::open(&dir.0.join("store")).unwrap();
    assert_eq!(fs::read(&staging).unwrap(), b"overlay");
    assert_ne!(first.staging_path("work"), second.staging_path("work"));
    // A host that is gone leaves an area with no lock holder; only that one is swept.
    let area = dir.0.join("store/staging");
    fs::create_dir(area.join("00000000deadbeef")).unwrap();
    fs::write(area.join("00000000deadbeef/overlay"), b"x").unwrap();
    fs::write(area.join("00000000deadbeef.lock"), b"").unwrap();
    let _third = SystemDiskStore::open(&dir.0.join("store")).unwrap();
    assert!(!area.join("00000000deadbeef").exists());
    assert_eq!(fs::read(&staging).unwrap(), b"overlay");
    drop(second);
    assert_eq!(fs::read(&staging).unwrap(), b"overlay");
}

#[test]
fn two_hosts_publishing_the_same_disk_id_publish_exactly_one_intact_disk() {
    let (dir, first) = store();
    let second = SystemDiskStore::open(&dir.0.join("store")).unwrap();
    base(&dir, &first, "base", "node-a");
    let barrier = std::sync::Barrier::new(2);
    let results: Vec<io::Result<DiskManifest>> = std::thread::scope(|scope| {
        let handles: Vec<_> = [(&first, "one"), (&second, "two")]
            .into_iter()
            .map(|(store, payload)| {
                let (barrier, first) = (&barrier, &first);
                scope.spawn(move || {
                    let staging = store.staging_path("next");
                    qcow2(&staging, Some(&first.disk_path("base")), payload);
                    barrier.wait();
                    // The callers of `finish` drop the staged file when it fails.
                    store
                        .finish(&staging, "next", Some("base"), "node-a")
                        .inspect_err(|_| fs::remove_file(&staging).unwrap())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let published: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    assert_eq!(published.len(), 1, "{results:?}");
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| e.kind() == io::ErrorKind::AlreadyExists)
    );
    // The winner's manifest describes exactly the disk in the store, through either store.
    for store in [&first, &second] {
        assert_eq!(store.manifest("next").unwrap(), *published[0]);
        store.verify("next").unwrap();
    }
    // The staging area is empty again for both.
    for store in [&first, &second] {
        assert_eq!(fs::read_dir(store.staging.dir()).unwrap().count(), 0);
    }
    assert!(
        fs::read_dir(dir.0.join("store/disks"))
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().starts_with('.'))
    );
}

#[test]
fn a_disk_without_manifest_left_by_a_crashed_publisher_does_not_block_its_id() {
    let (dir, store) = store();
    fs::write(store.disk_path("half"), b"crash residue").unwrap();
    base(&dir, &store, "half", "node-a");
    store.verify("half").unwrap();
}

#[test]
fn leases_removals_stages_and_children_are_consistent_across_two_stores() {
    let (dir, first) = store();
    let second = SystemDiskStore::open(&dir.0.join("store")).unwrap();
    base(&dir, &first, "a0", "node-a");
    child(&second, "a1", "a0", "1");
    let lease = first.lease("a1").unwrap();
    assert_eq!(
        second.remove("a1").unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(second.remove("a0").is_err(), "a1 depends on a0");
    drop(lease);
    let stages: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = [&first, &second, &first, &second]
            .into_iter()
            .map(|store| {
                scope.spawn(move || {
                    store
                        .publish_stage("web", BTreeMap::from([("node-a".into(), "a1".into())]))
                        .unwrap()
                        .generation
                })
            })
            .collect();
        let mut all: Vec<u64> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        all.sort();
        all
    });
    assert_eq!(stages, [1, 2, 3, 4]);
    assert!(first.remove("a1").is_err(), "a stage references a1");
}

/// A supervisor's session directory with the `lock` file its group holds.
fn session(dir: &Dir, name: &str) -> PathBuf {
    let path = dir.0.join(name);
    fs::create_dir(&path).unwrap();
    fs::write(path.join("lock"), b"").unwrap();
    fs::canonicalize(path).unwrap()
}

/// What the supervisor holds; a QEMU may or may not keep it.
fn hold(session: &Path) -> File {
    let file = File::open(session.join("lock")).unwrap();
    rustix::fs::flock(&file, FlockOperation::LockShared).unwrap();
    file
}

/// A group no process is in: ids above any `pid_max`.
fn empty_group(n: u32) -> Group {
    Group {
        boot: boot_id().unwrap(),
        pgid: u32::MAX - n,
        sid: u32::MAX - n,
    }
}

fn scratch(root: &Path, session: &Path, group: Group) -> HostScratch {
    HostScratch::open_as(root, Some(session), Some(group)).unwrap()
}

#[test]
fn scratch_lives_on_the_store_and_is_reclaimed_only_when_nothing_of_the_host_remains() {
    let (dir, store) = store();
    let root = store.root().to_owned();
    let live = session(&dir, "live");
    // A real child in a group of its own stands for a QEMU that closed the lock descriptor.
    use std::os::unix::process::CommandExt;
    let mut qemu = std::process::Command::new("sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let pgid = qemu.id();
    let group = Group {
        boot: boot_id().unwrap(),
        pgid,
        sid: u32::MAX,
    };
    let first = scratch(&root, &live, group);
    let path = first.dir().to_owned();
    assert!(path.starts_with(&root) && !first.is_private());
    assert_eq!(
        fs::read(live.join("scratch")).unwrap(),
        path.as_os_str().as_encoded_bytes()
    );
    fs::write(path.join("overlay"), b"x").unwrap();
    // The lock is free (supervisor and server are gone) but the group still has a process:
    // neither the next host nor the supervisor's reclaim touches the directory.
    let _next = HostScratch::open(&root, None).unwrap();
    assert!(!reclaim_scratch(&root, &live).unwrap());
    drop(first);
    assert!(path.join("overlay").is_file(), "dropping deletes nothing");
    // A held lock keeps it too, even with the group empty.
    qemu.kill().unwrap();
    qemu.wait().unwrap();
    let held = hold(&live);
    assert!(!reclaim_scratch(&root, &live).unwrap());
    drop(held);
    // A child that a parallel test is spawning inherits the lock until its exec.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !reclaim_scratch(&root, &live).unwrap() {
        assert!(std::time::Instant::now() < deadline, "the lock stayed held");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!path.exists());
    assert!(
        reclaim_scratch(&root, &live).unwrap(),
        "reclaiming twice is harmless"
    );
}

#[test]
fn a_vanished_session_proves_nothing_and_a_new_boot_proves_everything() {
    let (dir, store) = store();
    let root = store.root().to_owned();
    let (cleaned, rebooted) = (session(&dir, "cleaned"), session(&dir, "rebooted"));
    // The group of `cleaned` has a live process: this one.
    let me = Group::current().unwrap();
    let alive = scratch(&root, &cleaned, me);
    let mut old_boot = empty_group(1);
    old_boot.boot = "a boot that is over".into();
    let over = scratch(&root, &rebooted, old_boot);
    // A temporary-directory cleaner removed the session of the live host.
    fs::remove_dir_all(&cleaned).unwrap();
    // A group with nobody in it, from an earlier boot, is gone whatever its lock says.
    let _fresh = HostScratch::open(&root, None).unwrap();
    assert!(
        alive.dir().is_dir(),
        "no session and no lock is not a dead group"
    );
    assert!(!over.dir().exists());
}

#[test]
fn the_next_host_sweeps_supervised_scratch_with_an_empty_group_and_only_that() {
    let (dir, store) = store();
    let root = store.root().to_owned();
    let (gone, live, held) = (
        session(&dir, "gone"),
        session(&dir, "live"),
        session(&dir, "held"),
    );
    let _hold = hold(&held);
    let a = scratch(&root, &gone, empty_group(2));
    let c = scratch(&root, &live, Group::current().unwrap());
    let d = scratch(&root, &held, empty_group(3));
    let manual = HostScratch::open(&root, None).unwrap();
    assert!(manual.is_private());
    // `a` was swept by the opens after it; the others each have a reason to stay.
    assert!(!a.dir().exists());
    assert!(c.dir().is_dir() && d.dir().is_dir() && manual.dir().is_dir());
}

#[test]
fn a_session_without_its_lock_is_refused_and_reclaim_only_removes_this_sessions_scratch() {
    let (dir, store) = store();
    let root = store.root().to_owned();
    let bare = dir.0.join("bare");
    fs::create_dir(&bare).unwrap();
    assert!(HostScratch::open_as(&root, Some(&bare), Some(empty_group(4))).is_err());
    let evil = session(&dir, "evil");
    let victim = dir.0.join("victim");
    fs::create_dir(&victim).unwrap();
    fs::write(evil.join("scratch"), victim.as_os_str().as_encoded_bytes()).unwrap();
    assert!(reclaim_scratch(&root, &evil).is_err());
    assert!(victim.is_dir());
    // A scratch directory of another session is refused too.
    let mine = session(&dir, "mine");
    let other = scratch(&root, &mine, Group::current().unwrap());
    fs::write(
        evil.join("scratch"),
        other.dir().as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    assert!(reclaim_scratch(&root, &evil).is_err());
    assert!(other.dir().is_dir());
}

#[test]
fn stat_fields_survive_odd_command_names() {
    assert_eq!(stat_fields("42 (a) b) S 1 77 88 0 -1"), Some(('S', 77, 88)));
    assert_eq!(stat_fields("garbage"), None);
}

#[test]
fn a_supervisor_reclaims_its_group_from_inside_it_but_any_other_member_blocks() {
    use std::os::unix::process::CommandExt;
    let (dir, store) = store();
    let root = store.root().to_owned();
    let live = session(&dir, "leader");
    // The leader of the group stands for the supervisor that calls reclaim.
    let mut leader = std::process::Command::new("sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let pgid = leader.id();
    let group = Group {
        boot: boot_id().unwrap(),
        pgid,
        sid: u32::MAX,
    };
    let host = scratch(&root, &live, group);
    let path = host.dir().to_owned();
    // Another member of the group (a QEMU) keeps it, whoever asks.
    let mut member = std::process::Command::new("sleep")
        .arg("60")
        .process_group(pgid as i32)
        .spawn()
        .unwrap();
    assert!(!reclaim_scratch_ignoring(&root, &live, leader.id()).unwrap());
    // Asking for someone who is not in the group excludes nobody.
    assert!(!reclaim_scratch_ignoring(&root, &live, u32::MAX).unwrap());
    member.kill().unwrap();
    member.wait().unwrap();
    assert!(path.is_dir());
    // Only the caller is left: the reclaim goes through, and the sweep that excludes nobody
    // would not have.
    let _sweeper = HostScratch::open(&root, None).unwrap();
    assert!(path.is_dir());
    assert!(reclaim_scratch_ignoring(&root, &live, leader.id()).unwrap());
    assert!(!path.exists());
    leader.kill().unwrap();
    leader.wait().unwrap();
}
