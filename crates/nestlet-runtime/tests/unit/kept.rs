use std::io::ErrorKind;
use std::path::PathBuf;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("nestlet-kept-{tag}-{}", std::process::id()));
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

fn kept(store: &Arc<MachineStore>, id: &str, name: &str, clean: bool) -> KeptMachine {
    let machine = store
        .create(id, 1000, name, id.as_bytes().to_vec(), "alpine", "sha256:1")
        .unwrap();
    machine.publish().unwrap();
    machine.set_clean(clean).unwrap();
    machine
}

fn row_exists(store: &MachineStore, id: &str) -> bool {
    store.rows().unwrap().iter().any(|row| row.id == id)
}

#[test]
fn a_machine_that_stopped_cleanly_comes_back_with_its_definition() {
    let dir = Dir::new("round-trip");
    let first = MachineStore::open(&dir.0).unwrap();
    let machine = kept(&first, "m1", "web", true);
    fs::write(machine.dir().join("overlay.qcow2"), b"disk").unwrap();
    drop(machine);
    drop(first);
    let second = MachineStore::open(&dir.0).unwrap();
    let found = second.recover().unwrap();
    assert_eq!(found.len(), 1);
    let machine = &found[0];
    assert_eq!(machine.machine.id(), "m1");
    assert_eq!(
        (machine.name.as_str(), machine.request.as_slice()),
        ("web", &b"m1"[..])
    );
    assert_eq!(machine.image_reference, "alpine");
    assert_eq!(
        fs::read(machine.machine.dir().join("overlay.qcow2")).unwrap(),
        b"disk"
    );
}

#[test]
fn a_machine_whose_vm_was_running_when_its_host_died_is_removed() {
    let dir = Dir::new("unclean");
    let first = MachineStore::open(&dir.0).unwrap();
    let running = kept(&first, "run", "a", false);
    let stopped = kept(&first, "stop", "b", true);
    // Locks die with a host; here they are dropped.
    drop((running, stopped));
    let second = MachineStore::open(&dir.0).unwrap();
    let found = second.recover().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].machine.id(), "stop");
    assert!(!row_exists(&second, "run") && !second.root.join("run").exists());
}

#[test]
fn a_creation_or_removal_that_was_interrupted_is_finished() {
    let dir = Dir::new("interrupted");
    let first = MachineStore::open(&dir.0).unwrap();
    // Killed after the row and before the machine was published.
    let creating = first
        .create("c", 1000, "x", vec![], "alpine", "sha256:1")
        .unwrap();
    // Killed after marking the removal.
    let removing = kept(&first, "r", "y", true);
    removing
        .update("UPDATE machines SET state = 'removing' WHERE id = ?1")
        .unwrap();
    drop((creating, removing));
    let second = MachineStore::open(&dir.0).unwrap();
    assert!(second.recover().unwrap().is_empty());
    for id in ["c", "r"] {
        assert!(
            !row_exists(&second, id) && !second.root.join(id).exists(),
            "{id}"
        );
    }
    // The name can be used again.
    second
        .create("n", 1000, "x", vec![], "alpine", "sha256:1")
        .unwrap();
}

#[test]
fn a_machine_another_live_host_owns_is_left_alone() {
    let dir = Dir::new("shared");
    let first = MachineStore::open(&dir.0).unwrap();
    let owned = kept(&first, "m", "web", true);
    let second = MachineStore::open(&dir.0).unwrap();
    assert!(second.recover().unwrap().is_empty());
    assert!(row_exists(&second, "m") && owned.dir().exists());
}

#[test]
fn a_name_is_taken_once_across_hosts_and_unnamed_machines_do_not_clash() {
    let dir = Dir::new("names");
    let (first, second) = (
        MachineStore::open(&dir.0).unwrap(),
        MachineStore::open(&dir.0).unwrap(),
    );
    let web = first
        .create("a", 1000, "web", vec![], "alpine", "sha256:1")
        .unwrap();
    let error = second
        .create("b", 1000, "web", vec![], "alpine", "sha256:1")
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert!(
        !second.root.join("b").exists(),
        "a refused creation left a directory"
    );
    // Another user may take the same name.
    second
        .create("f", 1001, "web", vec![], "alpine", "sha256:1")
        .unwrap()
        .remove()
        .unwrap();
    second
        .create("c", 1000, "", vec![], "alpine", "sha256:1")
        .unwrap();
    second
        .create("d", 1000, "", vec![], "alpine", "sha256:1")
        .unwrap();
    web.remove().unwrap();
    assert!(!row_exists(&first, "a") && !first.root.join("a").exists());
    second
        .create("e", 1000, "web", vec![], "alpine", "sha256:1")
        .unwrap();
}

#[test]
fn rows_without_a_directory_and_directories_without_a_row_are_cleaned() {
    let dir = Dir::new("damaged");
    let first = MachineStore::open(&dir.0).unwrap();
    let lost = kept(&first, "lost", "a", true);
    let gone = lost.dir().to_owned();
    drop(lost);
    fs::remove_dir_all(gone).unwrap();
    let orphan = first.root.join("orphan");
    fs::create_dir(&orphan).unwrap();
    fs::write(orphan.join(".lock"), b"").unwrap();
    let fresh = first.root.join("starting");
    fs::create_dir(&fresh).unwrap();
    let second = MachineStore::open(&dir.0).unwrap();
    assert!(second.recover().unwrap().is_empty());
    assert!(!row_exists(&second, "lost"));
    assert!(!orphan.exists(), "a directory nobody owns was kept");
    assert!(
        fresh.exists(),
        "a creation that may still be starting was removed"
    );
}
