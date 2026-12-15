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
