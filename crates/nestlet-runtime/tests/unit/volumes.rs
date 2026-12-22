use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};

use super::*;

fn uid() -> u32 {
    rustix::process::geteuid().as_raw()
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

    /// A directory a caller would register, holding one file.
    fn external(&self, name: &str) -> PathBuf {
        let path = self.0.join("external").join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("keep"), b"mine").unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn store(dir: &Dir) -> VolumeStore {
    VolumeStore::open(&dir.0).unwrap()
}

fn kind<T: std::fmt::Debug>(result: io::Result<T>) -> ErrorKind {
    result.unwrap_err().kind()
}

fn text(path: &str) -> &Path {
    Path::new(path)
}

/// The managed directories of `owner`, by name.
fn managed(store: &VolumeStore, owner: u32) -> BTreeSet<String> {
    match fs::read_dir(store.data.join(owner.to_string())) {
        Ok(entries) => entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(error) if error.kind() == ErrorKind::NotFound => BTreeSet::new(),
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn recovery_identifies_the_live_creator_without_guessing_from_pid_alone() {
    let pid = std::process::id();
    let started = process_start(pid).unwrap() as i64;
    assert!(creator_alive(pid, started));
    assert!(!creator_alive(pid, started + 1));
    assert!(creator_alive(0, 0));
}

#[test]
fn explicitly_user_mode_stores_keep_data_and_ownership_isolated() {
    let first = Dir::new("explicit-mode-first");
    let second = Dir::new("explicit-mode-second");
    let a = VolumeStore::open_for_mode(&first.0, false).unwrap();
    let b = VolumeStore::open_for_mode(&second.0, false).unwrap();

    let volume = a.create(uid(), "data", None).unwrap();
    fs::write(text(&volume.path).join("value"), b"first").unwrap();
    let other = b.create(uid(), "data", None).unwrap();
    assert_ne!(volume.path, other.path);
    assert!(!text(&other.path).join("value").exists());
    let another_uid = uid().wrapping_add(1);
    let external = first.external("wrong-owner");
    assert_eq!(
        kind(a.create(another_uid, "outside", Some(external.to_str().unwrap()))),
        ErrorKind::PermissionDenied
    );
}

#[test]
fn independent_copy_directories_are_private_and_not_reused() {
    let dir = Dir::new("copies");
    let store = store(&dir);
    let first = store.allocate_copy(uid()).unwrap();
    let second = store.allocate_copy(uid()).unwrap();
    assert_ne!(first, second);
    assert_eq!(
        fs::metadata(&first).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::write(first.join("data"), b"first").unwrap();
    assert_eq!(fs::read_dir(&second).unwrap().count(), 0);
}

#[test]
fn recovery_cleans_only_copies_of_dead_hosts() {
    let dir = Dir::new("recover-copies");
    let store = store(&dir);
    let live = store.allocate_copy(uid()).unwrap();
    let dead = store.allocate_copy(uid()).unwrap();
    fs::write(dead.join("contents"), b"copy").unwrap();
    let outside = dir.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"outside").unwrap();
    std::os::unix::fs::symlink(&outside, dead.join("link")).unwrap();
    let unrelated = dead.parent().unwrap().join("unregistered");
    fs::create_dir(&unrelated).unwrap();
    fs::write(unrelated.join("keep"), b"mine").unwrap();
    let id = dead.file_name().unwrap().to_str().unwrap();
    store
        .db
        .write(|tx| {
            tx.execute(
                "UPDATE volume_copies SET boot_id = 'old-boot' WHERE id = ?1",
                [id],
            )
            .map_err(sql)?;
            Ok(())
        })
        .unwrap();

    let other = VolumeStore::open(&dir.0).unwrap();
    assert!(live.is_dir());
    assert!(!dead.exists());
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"outside");
    assert_eq!(fs::read(unrelated.join("keep")).unwrap(), b"mine");
    assert_eq!(
        other.remove_copy(uid(), &unrelated).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    store.remove_copy(uid(), &live).unwrap();
    assert!(!live.exists());
}

#[test]
fn a_volume_without_a_path_gets_an_empty_managed_directory_the_owner_can_use() {
    let dir = Dir::new("managed");
    let store = store(&dir);
    let manifest = store.create(uid(), "data", None).unwrap();
    assert_eq!(manifest.name, "data");
    let path = text(&manifest.path);
    assert!(path.is_absolute());
    assert!(path.starts_with(store.data.join(uid().to_string())));
    assert_eq!(fs::read_dir(path).unwrap().count(), 0, "not empty");
    // Owner-accessible and private to the owner.
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::write(path.join("probe"), b"x").unwrap();
    let (opened, mounted) = store.open_volume(uid(), "data", "").unwrap();
    assert_eq!(opened, manifest);
    assert!(!mounted);
    assert_eq!(store.manifest(uid(), "data").unwrap(), manifest);
}

#[test]
fn a_supplied_directory_is_registered_in_place_without_touching_its_contents() {
    let dir = Dir::new("external");
    let store = store(&dir);
    let path = dir.external("shared");
    let before = fs::metadata(&path).unwrap().permissions().mode();
    let manifest = store
        .create(uid(), "shared", Some(path.to_str().unwrap()))
        .unwrap();
    assert_eq!(text(&manifest.path), path);
    assert_eq!(fs::read(path.join("keep")).unwrap(), b"mine");
    assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode(), before);
    // The host made nothing for it in its managed storage.
    assert!(managed(&store, uid()).is_empty());
    // Two names may refer to one directory; each has its own identity.
    let again = store
        .create(uid(), "twin", Some(path.to_str().unwrap()))
        .unwrap();
    assert_ne!(again.id, manifest.id);
    assert_eq!(again.path, manifest.path);
}

#[test]
fn removing_a_registration_keeps_both_kinds_of_directory_and_their_data() {
    let dir = Dir::new("keep");
    let store = store(&dir);
    let external = dir.external("shared");
    let outside = store
        .create(uid(), "shared", Some(external.to_str().unwrap()))
        .unwrap();
    let inside = store.create(uid(), "managed", None).unwrap();
    fs::write(text(&inside.path).join("data"), b"kept").unwrap();

    assert_eq!(store.remove(uid(), "shared", "").unwrap(), outside);
    assert_eq!(store.remove(uid(), "managed", &inside.id).unwrap(), inside);
    assert_eq!(fs::read(external.join("keep")).unwrap(), b"mine");
    assert_eq!(fs::read(text(&inside.path).join("data")).unwrap(), b"kept");
    for name in ["shared", "managed"] {
        assert_eq!(kind(store.manifest(uid(), name)), ErrorKind::NotFound);
        assert_eq!(
            kind(store.open_volume(uid(), name, "")),
            ErrorKind::NotFound
        );
        assert_eq!(kind(store.remove(uid(), name, "")), ErrorKind::NotFound);
    }
    // Its lock file went with the registration; nothing else of the host's is left behind.
    assert_eq!(fs::read_dir(&store.locks).unwrap().count(), 0);
}

#[test]
fn a_reused_name_is_a_new_volume_with_another_directory_and_the_old_handle_is_stale() {
    let dir = Dir::new("reuse");
    let store = store(&dir);
    let old = store.create(uid(), "data", None).unwrap();
    fs::write(text(&old.path).join("old"), b"old").unwrap();
    store.remove(uid(), "data", &old.id).unwrap();
    let new = store.create(uid(), "data", None).unwrap();

    assert_ne!(new.id, old.id);
    assert_ne!(new.path, old.path);
    assert_eq!(fs::read_dir(text(&new.path)).unwrap().count(), 0);
    assert_eq!(fs::read(text(&old.path).join("old")).unwrap(), b"old");
    // A handle of the removed volume resolves to nothing, whatever the operation, and the
    // volume that took its name is untouched.
    assert_eq!(
        kind(store.open_volume(uid(), "data", &old.id)),
        ErrorKind::NotFound
    );
    assert_eq!(
        kind(store.lease(uid(), "data", &old.id)),
        ErrorKind::NotFound
    );
    assert_eq!(
        kind(store.remove(uid(), "data", &old.id)),
        ErrorKind::NotFound
    );
    assert_eq!(store.open_volume(uid(), "data", &new.id).unwrap().0, new);
    drop(store.lease(uid(), "data", &new.id).unwrap());
    // An empty id means any generation.
    assert_eq!(store.remove(uid(), "data", "").unwrap(), new);
}

#[test]
fn a_registration_can_be_replaced_only_by_naming_it_again_after_its_removal() {
    let dir = Dir::new("duplicate");
    let store = store(&dir);
    let first = store.create(uid(), "data", None).unwrap();
    assert_eq!(
        kind(store.create(uid(), "data", None)),
        ErrorKind::AlreadyExists
    );
    let external = dir.external("other");
    assert_eq!(
        kind(store.create(uid(), "data", Some(external.to_str().unwrap()))),
        ErrorKind::AlreadyExists
    );
    // The refusals changed nothing and left no managed directory behind.
    assert_eq!(store.manifest(uid(), "data").unwrap(), first);
    assert_eq!(managed(&store, uid()).len(), 1);
    assert_eq!(fs::read_dir(&store.locks).unwrap().count(), 1);
    assert_eq!(fs::read(external.join("keep")).unwrap(), b"mine");
}

#[test]
fn names_that_are_not_valid_create_nothing() {
    let dir = Dir::new("names");
    let store = store(&dir);
    for name in ["", ".hidden", "a/b", "../x", "a b", &"n".repeat(65)] {
        assert_eq!(
            kind(store.create(uid(), name, None)),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
        assert_eq!(
            kind(store.manifest(uid(), name)),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
        assert_eq!(
            kind(store.open_volume(uid(), name, "")),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
        assert_eq!(
            kind(store.remove(uid(), name, "")),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
    }
    assert!(managed(&store, uid()).is_empty());
    assert_eq!(fs::read_dir(&store.locks).unwrap().count(), 0);
    assert_eq!(kind(store.manifest(uid(), "absent")), ErrorKind::NotFound);
}

#[test]
fn paths_that_are_not_usable_directories_are_refused_without_a_registration() {
    let dir = Dir::new("paths");
    let store = store(&dir);
    let file = dir.0.join("file");
    fs::write(&file, b"x").unwrap();
    let locked = dir.external("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let missing = dir.0.join("missing");
    let traversal = format!("{}/../external", dir.0.display());
    let unreadable = locked.to_str().unwrap().to_owned();
    let mut cases: Vec<(&str, ErrorKind)> = vec![
        ("", ErrorKind::InvalidInput),
        ("relative/dir", ErrorKind::InvalidInput),
        ("./here", ErrorKind::InvalidInput),
        (&traversal, ErrorKind::InvalidInput),
        ("/..", ErrorKind::InvalidInput),
        (file.to_str().unwrap(), ErrorKind::InvalidInput),
        ("/dir\0nul", ErrorKind::InvalidInput),
        (missing.to_str().unwrap(), ErrorKind::NotFound),
    ];
    // Root passes the permission check, as the host's own checks do for it.
    if uid() != 0 {
        cases.push((&unreadable, ErrorKind::PermissionDenied));
    }
    for (path, expected) in cases {
        assert_eq!(
            kind(store.create(uid(), "data", Some(path))),
            expected,
            "{path:?}"
        );
        assert_eq!(
            kind(store.manifest(uid(), "data")),
            ErrorKind::NotFound,
            "{path:?}"
        );
    }
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(fs::read_dir(&store.locks).unwrap().count(), 0);
    assert!(managed(&store, uid()).is_empty());
    assert_eq!(fs::read(&file).unwrap(), b"x");
}

#[test]
fn a_volume_of_another_user_is_refused_and_leaves_nothing_behind() {
    let dir = Dir::new("other-user");
    let store = store(&dir);
    let other = uid() + 1;
    assert_eq!(
        kind(store.create(other, "data", None)),
        ErrorKind::PermissionDenied
    );
    let external = dir.external("theirs");
    assert_eq!(
        kind(store.create(other, "data", Some(external.to_str().unwrap()))),
        ErrorKind::PermissionDenied
    );
    assert!(managed(&store, other).is_empty());
    assert_eq!(kind(store.manifest(other, "data")), ErrorKind::NotFound);
    // A name of one user is invisible to another.
    store.create(uid(), "data", None).unwrap();
    assert_eq!(kind(store.manifest(other, "data")), ErrorKind::NotFound);
    assert_eq!(kind(store.lease(other, "data", "")), ErrorKind::NotFound);
    assert_eq!(kind(store.remove(other, "data", "")), ErrorKind::NotFound);
    assert!(store.manifest(uid(), "data").is_ok());
}

#[test]
fn machines_share_one_volume_and_removal_waits_for_the_last_of_them() {
    let dir = Dir::new("readers");
    let store = store(&dir);
    let manifest = store.create(uid(), "data", None).unwrap();
    let first = store.lease(uid(), "data", &manifest.id).unwrap();
    let second = store.lease(uid(), "data", "").unwrap();
    let third = store.lease(uid(), "data", &manifest.id).unwrap();
    assert_eq!(first.path(), text(&manifest.path));
    assert_eq!(second.path(), first.path());
    assert!(
        store.open_volume(uid(), "data", "").unwrap().1,
        "mounted is not reported"
    );

    let error = store.remove(uid(), "data", "").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResourceBusy);
    assert!(error.to_string().contains("volume in use: data"), "{error}");
    drop(first);
    drop(second);
    assert_eq!(
        kind(store.remove(uid(), "data", "")),
        ErrorKind::ResourceBusy
    );
    // Still registered, unchanged, and usable by one more machine.
    assert_eq!(store.manifest(uid(), "data").unwrap(), manifest);
    drop(store.lease(uid(), "data", "").unwrap());
    drop(third);
    assert!(!store.open_volume(uid(), "data", "").unwrap().1);
    store.remove(uid(), "data", "").unwrap();
    assert!(text(&manifest.path).is_dir());
}

#[test]
fn looking_a_volume_up_never_makes_a_machine_start_fail() {
    let dir = Dir::new("lookup-race");
    let store = Arc::new(store(&dir));
    store.create(uid(), "data", None).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let looker = {
        let (store, stop) = (store.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                store.open_volume(uid(), "data", "").unwrap();
            }
        })
    };
    for _ in 0..2000 {
        drop(
            store
                .lease(uid(), "data", "")
                .expect("a status lookup held the volume exclusively"),
        );
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    looker.join().unwrap();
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
fn a_crashed_user_does_not_keep_the_volume_in_use() {
    let dir = Dir::new("crash");
    let store = store(&dir);
    let manifest = store.create(uid(), "data", None).unwrap();
    // Another process uses it, as a host that died holding a machine would have.
    let mut user = std::process::Command::new("sh")
        .args(["-c", "exec 3<\"$1\"; flock -s 3; exec sleep 60", "sh"])
        .arg(store.lock_path(&manifest.id))
        .spawn()
        .unwrap();
    let held = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        store
            .open_volume(uid(), "data", "")
            .is_ok_and(|(_, mounted)| mounted)
    });
    assert!(held, "the other process never took the lock");
    // Used by it and by us at once.
    drop(store.lease(uid(), "data", "").unwrap());
    assert_eq!(
        kind(store.remove(uid(), "data", "")),
        ErrorKind::ResourceBusy
    );
    user.kill().unwrap();
    user.wait().unwrap();
    store
        .remove(uid(), "data", "")
        .expect("the lock outlived its user");
    assert!(text(&manifest.path).is_dir());
}

#[test]
fn data_and_registrations_survive_a_new_store() {
    let dir = Dir::new("restart");
    let external = dir.external("shared");
    let (managed_one, external_one) = {
        let store = store(&dir);
        (
            store.create(uid(), "managed", None).unwrap(),
            store
                .create(uid(), "shared", Some(external.to_str().unwrap()))
                .unwrap(),
        )
    };
    let store = store(&dir);
    assert_eq!(store.manifest(uid(), "managed").unwrap(), managed_one);
    assert_eq!(store.manifest(uid(), "shared").unwrap(), external_one);
    drop(store.lease(uid(), "managed", &managed_one.id).unwrap());
    assert_eq!(fs::read(external.join("keep")).unwrap(), b"mine");
}

#[test]
fn two_hosts_creating_the_same_volume_get_one_volume_and_one_refusal() {
    let dir = Dir::new("create-race");
    let hosts = [Arc::new(store(&dir)), Arc::new(store(&dir))];
    let rounds = 8;
    let mut winners = 0;
    for round in 0..rounds {
        let name = format!("data{round}");
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = hosts
            .iter()
            .map(|host| {
                let (host, barrier, name) = (host.clone(), barrier.clone(), name.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    host.create(uid(), &name, None)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let created: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
        assert_eq!(created.len(), 1, "{name}: {results:?}");
        winners += 1;
        let loser = results.iter().find_map(|r| r.as_ref().err()).unwrap();
        assert_eq!(loser.kind(), ErrorKind::AlreadyExists, "{name}");
        // Both hosts see the winner, and only its directory exists.
        for host in &hosts {
            assert_eq!(&host.manifest(uid(), &name).unwrap(), created[0]);
        }
    }
    assert_eq!(managed(&hosts[0], uid()).len(), winners);
    assert_eq!(fs::read_dir(&hosts[0].locks).unwrap().count(), winners);
}

#[test]
fn a_machine_of_one_host_blocks_the_removal_by_another_and_its_handle_goes_stale() {
    let dir = Dir::new("two-hosts");
    let (a, b) = (store(&dir), store(&dir));
    let manifest = a.create(uid(), "data", None).unwrap();
    let lease = a.lease(uid(), "data", "").unwrap();
    assert_eq!(kind(b.remove(uid(), "data", "")), ErrorKind::ResourceBusy);
    assert!(b.open_volume(uid(), "data", "").unwrap().1);
    // Both hosts may use it together.
    drop(b.lease(uid(), "data", &manifest.id).unwrap());
    drop(lease);
    assert_eq!(b.remove(uid(), "data", &manifest.id).unwrap(), manifest);
    // The other host sees it gone, and a volume created again under the name is another one.
    assert_eq!(kind(a.lease(uid(), "data", "")), ErrorKind::NotFound);
    let again = a.create(uid(), "data", None).unwrap();
    assert_eq!(
        kind(b.lease(uid(), "data", &manifest.id)),
        ErrorKind::NotFound
    );
    assert_eq!(b.manifest(uid(), "data").unwrap(), again);
}

#[test]
fn removal_racing_with_a_start_leaves_either_a_use_or_a_removal_never_both() {
    let dir = Dir::new("remove-race");
    let hosts = [Arc::new(store(&dir)), Arc::new(store(&dir))];
    for round in 0..8 {
        let name = format!("data{round}");
        hosts[0].create(uid(), &name, None).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let user = {
            let (host, barrier, name) = (hosts[0].clone(), barrier.clone(), name.clone());
            std::thread::spawn(move || {
                barrier.wait();
                host.lease(uid(), &name, "").map(|lease| {
                    // While held, the registration cannot go.
                    let removed = host.remove(uid(), &name, "");
                    drop(lease);
                    removed
                })
            })
        };
        let remover = {
            let (host, barrier, name) = (hosts[1].clone(), barrier.clone(), name.clone());
            std::thread::spawn(move || {
                barrier.wait();
                host.remove(uid(), &name, "")
            })
        };
        let (used, removed) = (user.join().unwrap(), remover.join().unwrap());
        match (used, removed) {
            // The start won: removal during it was refused, and the remover either lost too
            // or ran after the lease was gone.
            (Ok(inner), removed) => {
                assert_eq!(inner.unwrap_err().kind(), ErrorKind::ResourceBusy, "{name}");
                if let Err(error) = removed {
                    assert_eq!(error.kind(), ErrorKind::ResourceBusy, "{name}");
                }
            }
            // The removal won: the start found nothing.
            // (or was refused while the removal held it).
            (Err(error), Ok(_)) => assert!(
                matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ResourceBusy),
                "{name}: {error}"
            ),
            (Err(error), Err(other)) => panic!("{name}: both failed: {error}, {other}"),
        }
    }
}

#[test]
fn an_old_image_registry_is_refused_and_its_data_is_kept() {
    let dir = Dir::new("legacy");
    let db = dir.0.join("nestlet.db");
    let image = dir.0.join("legacy-volume.img");
    fs::write(&image, b"ext4 image").unwrap();
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE volumes (name TEXT PRIMARY KEY, id TEXT NOT NULL, bytes INTEGER NOT NULL,
                state TEXT NOT NULL, owner_uid INTEGER NOT NULL, created_at INTEGER NOT NULL);
             INSERT INTO volumes VALUES ('data', 'old-id', 1048576, 'ready', 0, 0);
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let before = fs::read(&db).unwrap();
    let error = VolumeStore::open(&dir.0).unwrap_err();
    assert!(
        error.to_string().contains("legacy image volumes"),
        "{error}"
    );
    assert_eq!(fs::read(&db).unwrap(), before, "the registry was modified");
    assert_eq!(fs::read(&image).unwrap(), b"ext4 image");
    // Not retried into a half-migrated state.
    assert!(VolumeStore::open(&dir.0).is_err());
    let conn = rusqlite::Connection::open(&db).unwrap();
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM volumes WHERE id = 'old-id'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1);
}
