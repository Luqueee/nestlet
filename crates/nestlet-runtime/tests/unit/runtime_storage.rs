use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::*;

fn root_path(storage: &RuntimeStorage) -> std::path::PathBuf {
    format!("/proc/self/fd/{}", storage.directory.as_raw_fd()).into()
}

#[test]
fn isolated_storage_confines_paths_and_metadata() {
    let user_namespace = std::fs::read_link("/proc/self/ns/user").unwrap();
    let mount_namespace = std::fs::read_link("/proc/self/ns/mnt").unwrap();
    let dumpable = unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) };
    let one = RuntimeStorage::scratch();
    let two = RuntimeStorage::scratch();
    assert_eq!(
        std::fs::read_link("/proc/self/ns/user").unwrap(),
        user_namespace
    );
    assert_eq!(
        std::fs::read_link("/proc/self/ns/mnt").unwrap(),
        mount_namespace
    );
    assert_eq!(
        unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) },
        dumpable
    );
    one.create_dir(Path::new("nested")).unwrap();
    let mut file = one
        .open_file(Path::new("nested/item"), StorageFileMode::CreateNew)
        .unwrap();
    file.write_all(b"private").unwrap();
    drop(file);
    let mut content = String::new();
    one.open_file(Path::new("nested/item"), StorageFileMode::Read)
        .unwrap()
        .read_to_string(&mut content)
        .unwrap();
    assert_eq!(content, "private");
    assert_eq!(
        two.open_file(Path::new("nested/item"), StorageFileMode::Read)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    for path in [".", "../etc/passwd", "nested/../item", "/etc/passwd"] {
        assert_eq!(
            one.open_file(Path::new(path), StorageFileMode::Read)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            one.create_dir(Path::new(path)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    symlink("/etc", root_path(&one).join("escape")).unwrap();
    assert!(
        one.open_file(Path::new("escape/passwd"), StorageFileMode::Read)
            .is_err()
    );
    assert!(one.create_dir(Path::new("escape/child")).is_err());

    one.create_dir_all(Path::new("temporary/deep/tree"))
        .unwrap();
    one.open_file(
        Path::new("temporary/deep/tree/file"),
        StorageFileMode::CreateNew,
    )
    .unwrap()
    .write_all(b"remove")
    .unwrap();
    one.remove_tree(Path::new("temporary")).unwrap();
    assert!(
        one.open_file(Path::new("temporary/deep/tree/file"), StorageFileMode::Read)
            .is_err()
    );
    assert_eq!(
        one.remove_tree(Path::new(".")).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    symlink("/etc/passwd", root_path(&one).join("link")).unwrap();
    one.remove_tree(Path::new("link")).unwrap();
    assert!(!root_path(&one).join("link").exists());

    let metadata = one.metadata();
    let shared = metadata.clone();
    metadata.set_disk_owner("disk", 123).unwrap();
    assert_eq!(shared.disk_owner("disk").unwrap(), Some(123));
    assert_eq!(two.metadata().disk_owner("disk").unwrap(), None);
}

#[test]
#[ignore = "requires a packaged engine; set NESTLET_TEST_ENGINE_DIR"]
fn real_resources_use_owned_storage_and_verified_qemu_img() {
    use nestlet_vmm::Backend;
    use sha2::{Digest, Sha256};

    let engine_dir = std::path::PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
    let manifest = std::fs::read(engine_dir.join("MANIFEST.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let engine = crate::VerifiedEngine::open(
        &engine_dir,
        value["version"].as_str().unwrap(),
        Sha256::digest(&manifest).into(),
        1 << 32,
    )
    .unwrap();
    let storage = Arc::new(RuntimeStorage::scratch());
    let owner = storage.process_owner().unwrap();
    engine
        .install_engine(&owner, Path::new("/verified-engine"))
        .unwrap();
    storage
        .copy_engine_asset(&engine, "guest/blank.qcow2", Path::new("base.qcow2"))
        .unwrap();
    let base = storage.logical_path(Path::new("base.qcow2")).unwrap();
    let backend = crate::QemuBackend::new(
        "/verified-engine/bin/qemu-system-x86_64".into(),
        "/verified-engine/bin/qemu-img".into(),
    )
    .with_process_owner(owner);
    let store = crate::SystemDiskStore::open_volatile(&storage).unwrap();
    store.import_base("base", "system", &base).unwrap();
    let mut parent = "base";
    for id in ["child", "grandchild"] {
        let path = store.verify(parent).unwrap();
        let overlay = storage
            .logical_path(Path::new(&format!("{id}.qcow2")))
            .unwrap();
        backend
            .disks()
            .create_overlay(&path, overlay.clone(), Duration::from_secs(30))
            .unwrap();
        store
            .adopt(&backend, &overlay, id, parent, Duration::from_secs(30))
            .unwrap();
        store.verify(id).unwrap();
        parent = id;
    }
    let disk = store.root().join("disks/base.qcow2");
    let moved = store.root().join("disks/moved.qcow2");
    std::fs::rename(&disk, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &disk).unwrap();
    assert!(store.verify("child").is_err());
    std::fs::remove_file(&disk).unwrap();
    std::fs::rename(&moved, &disk).unwrap();
    let run_root = storage.logical_path(Path::new("runtime/run")).unwrap();
    let mut resources = crate::Resources::prepare_with_workspace(
        backend.disks(),
        &base,
        None,
        false,
        Some(&run_root),
        Duration::from_secs(30),
    )
    .unwrap();
    assert!(resources.directory().starts_with(&run_root));
    assert!(resources.listener().is_none());
    let (host, child) = resources.control_pair().unwrap().unwrap();
    drop(host);
    drop(child);
    let directory = resources.directory().to_owned();
    resources.cleanup().unwrap();
    assert!(!directory.exists());
    assert!(
        storage
            .open_file(Path::new("base.qcow2"), StorageFileMode::Read)
            .is_ok()
    );
}

#[tokio::test]
#[ignore = "requires a packaged engine and KVM; set NESTLET_TEST_ENGINE_DIR"]
async fn embedded_dispatch_and_repeated_close() {
    use crate::host_grpc::machines::wire;
    use prost::Message;
    use sha2::{Digest, Sha256};

    let engine_dir = std::path::PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
    let manifest = std::fs::read(engine_dir.join("MANIFEST.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let data = tempfile::tempdir().unwrap();
    let runtime = Arc::new(
        crate::EmbeddedRuntime::new(
            &engine_dir,
            value["version"].as_str().unwrap(),
            Sha256::digest(&manifest).into(),
            1 << 32,
            &crate::EmbeddedOptions {
                data_dir: Some(data.path().join("sdk")),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let response = runtime.unary("NegotiateCapabilities", &[]).await.unwrap();
    let capabilities = wire::NegotiateCapabilitiesResponse::decode(response.as_slice()).unwrap();
    assert!(capabilities.images);
    assert!(runtime.unary("ListImages", &[0xff]).await.is_err());
    let (archive, _) = crate::images::tests::archive(
        &[crate::images::tests::layer(&[("hello", Some(b"world"))])],
        crate::images::tests::CREATED,
    );
    let header = wire::LoadImageRequest {
        part: Some(wire::load_image_request::Part::Header(wire::LoadHeader {
            tag: "app".into(),
        })),
    };
    let data = wire::LoadImageRequest {
        part: Some(wire::load_image_request::Part::Data(archive)),
    };
    let input = Box::pin(tokio_stream::iter(vec![
        Ok(header.encode_to_vec()),
        Ok(data.encode_to_vec()),
    ]));
    let image = runtime.client_stream("LoadImage", input).await.unwrap();
    let image = wire::Image::decode(image.as_slice()).unwrap();
    assert!(!image.digest.is_empty());
    use tokio_stream::StreamExt;
    let request = wire::SaveImageRequest {
        host_id: String::new(),
        reference: "app".into(),
    };
    let mut stream = runtime
        .server_stream("SaveImage", &request.encode_to_vec())
        .await
        .unwrap();
    let mut saved = Vec::new();
    while let Some(message) = stream.next().await {
        let message = wire::SaveImageResponse::decode(message.unwrap().as_slice()).unwrap();
        if let Some(wire::save_image_response::Part::Data(bytes)) = message.part {
            saved.extend(bytes);
        }
    }
    assert!(!saved.is_empty());
    drop(stream);
    let (one, two) = tokio::join!(runtime.close(), runtime.close());
    one.unwrap();
    two.unwrap();
    assert!(runtime.unary("ListImages", &[]).await.is_err());
}

#[test]
#[ignore = "requires a packaged engine; set NESTLET_TEST_ENGINE_DIR"]
fn volatile_service_uses_verified_engine_and_in_memory_stores() {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::AtomicBool;

    let engine_dir = std::path::PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
    let manifest = std::fs::read(engine_dir.join("MANIFEST.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let engine = crate::VerifiedEngine::open(
        &engine_dir,
        value["version"].as_str().unwrap(),
        Sha256::digest(&manifest).into(),
        1 << 32,
    )
    .unwrap();
    let storage = Arc::new(RuntimeStorage::scratch());
    let owner = storage.process_owner().unwrap();
    let (service, _) = crate::host_grpc::embedded_service(
        &storage,
        &engine,
        &owner,
        2,
        Duration::from_secs(30),
        u64::MAX,
        Vec::new(),
    )
    .unwrap();
    service.shutdown(&AtomicBool::new(false)).unwrap();
    drop(service);
    owner.kill().unwrap();
    owner.wait_all(Duration::from_secs(10)).unwrap();
}

#[test]
#[ignore = "requires a packaged engine and KVM; set NESTLET_TEST_ENGINE_DIR"]
fn volatile_host_boots_real_guest_without_daemon() {
    use sha2::{Digest, Sha256};

    let engine_dir = std::path::PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
    let manifest = std::fs::read(engine_dir.join("MANIFEST.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let engine = crate::VerifiedEngine::open(
        &engine_dir,
        value["version"].as_str().unwrap(),
        Sha256::digest(&manifest).into(),
        1 << 32,
    )
    .unwrap();
    let storage = Arc::new(RuntimeStorage::scratch());
    let owner = storage.process_owner().unwrap();
    let prefix = Path::new("/verified-engine");
    engine.install_engine(&owner, prefix).unwrap();
    let backend = crate::QemuBackend::new(
        prefix.join("bin/qemu-system-x86_64"),
        prefix.join("bin/qemu-img"),
    )
    .with_data_dir(prefix.join("share/qemu"))
    .with_qmp_stream()
    .with_passt_stream()
    .with_process_owner(owner.clone());
    let host = crate::Host::new_embedded(&storage, &engine, Arc::new(backend), prefix).unwrap();
    let mut workspace = crate::Workspace::start(host.workspace_config()).unwrap();
    workspace.stop().unwrap();
    owner.kill().unwrap();
    owner.wait_all(Duration::from_secs(10)).unwrap();
}

#[test]
fn volatile_stores_share_only_their_own_metadata_and_staging() {
    let first = Arc::new(RuntimeStorage::scratch());
    let second = Arc::new(RuntimeStorage::scratch());
    let disks = crate::SystemDiskStore::open_volatile(&first).unwrap();
    let volumes = crate::VolumeStore::open_volatile(&first).unwrap();
    let images = crate::ImageCatalog::open_embedded(&first, crate::ImageLimits::default()).unwrap();
    let other = crate::SystemDiskStore::open_volatile(&second).unwrap();
    disks.set_owner("disk", 123).unwrap();
    assert_eq!(first.metadata().disk_owner("disk").unwrap(), Some(123));
    assert_eq!(second.metadata().disk_owner("disk").unwrap(), None);
    assert!(!images.staging_file().unwrap().starts_with(disks.root()));
    assert_ne!(disks.root(), other.root());
    drop((images, volumes, disks, other));
}

#[test]
fn verified_external_cwd_does_not_leak_its_descriptor() {
    use std::os::fd::AsRawFd;

    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("marker"), b"safe").unwrap();
    let pinned = std::fs::File::open(temp.path()).unwrap();
    let fd = pinned.as_raw_fd();
    let storage = Arc::new(RuntimeStorage::scratch());
    let owner = storage.process_owner().unwrap();
    let mut command = nestlet_vmm::ProcessCommand::new(Path::new("/bin/sh"));
    command.arguments.extend([
        "-c".into(),
        format!("test ! -e /proc/self/fd/{fd} && cat marker").into(),
    ]);
    command.stdout = nestlet_vmm::ProcessRedirect::Pipe;
    command.set_verified_cwd(temp.path(), pinned.into());
    command.isolate_share();
    let output = nestlet_vmm::spawn_embedded(&owner, command)
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"safe");
}

#[test]
fn verified_external_cwd_rejects_replacement_during_spawn() {
    use std::{
        os::unix::fs::symlink,
        sync::atomic::{AtomicBool, Ordering},
    };
    let temp = tempfile::tempdir().unwrap();
    let safe = temp.path().join("safe");
    let other = temp.path().join("other");
    std::fs::create_dir(&safe).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::write(safe.join("marker"), b"safe").unwrap();
    std::fs::write(other.join("marker"), b"other").unwrap();
    let link = temp.path().join("link");
    let swap = temp.path().join("swap");
    symlink(&safe, &link).unwrap();
    let pinned = std::fs::File::open(&link).unwrap();
    let storage = Arc::new(RuntimeStorage::scratch());
    let owner = storage.process_owner().unwrap();
    symlink(&other, &swap).unwrap();
    std::fs::rename(&swap, &link).unwrap();
    let mut replaced = nestlet_vmm::ProcessCommand::new(Path::new("/bin/cat"));
    replaced.set_verified_cwd(&link, pinned.try_clone().unwrap().into());
    replaced.isolate_share();
    assert_eq!(
        nestlet_vmm::spawn_embedded(&owner, replaced)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ESTALE)
    );
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let target_link = link.clone();
    let worker = std::thread::spawn(move || {
        while !thread_stop.load(Ordering::Relaxed) {
            for target in [&other, &safe] {
                symlink(target, &swap).unwrap();
                std::fs::rename(&swap, &target_link).unwrap();
            }
        }
    });
    struct StopRace(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
    impl Drop for StopRace {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            if let Some(worker) = self.1.take() {
                let _ = worker.join();
            }
        }
    }
    let mut guard = StopRace(stop, Some(worker));
    let mut accepted = 0;
    for _ in 0..30 {
        let mut command = nestlet_vmm::ProcessCommand::new(Path::new("/bin/cat"));
        command.arguments.push("marker".into());
        command.stdout = nestlet_vmm::ProcessRedirect::Pipe;
        command.set_verified_cwd(&link, pinned.try_clone().unwrap().into());
        command.isolate_share();
        match nestlet_vmm::spawn_embedded(&owner, command) {
            Ok(child) => {
                let output = child.wait_with_output().unwrap();
                assert!(output.status.success());
                assert_eq!(output.stdout, b"safe");
                accepted += 1;
            }
            Err(error) => assert_eq!(error.raw_os_error(), Some(libc::ESTALE), "{error}"),
        }
    }
    guard.0.store(true, Ordering::Relaxed);
    guard.1.take().unwrap().join().unwrap();
    assert!(
        accepted > 0,
        "race never exercised successful pinned starts"
    );
}

#[test]
fn confined_hard_links_reject_symlink_sources_and_parents() {
    let storage = RuntimeStorage::scratch();
    storage.create_dir_all(Path::new("captures")).unwrap();
    let mut source = storage
        .open_file(Path::new("source"), StorageFileMode::CreateNew)
        .unwrap();
    source.write_all(b"disk").unwrap();
    storage
        .link_file(Path::new("source"), Path::new("captures/view"))
        .unwrap();
    let mut linked = storage
        .open_file(Path::new("captures/view"), StorageFileMode::Read)
        .unwrap();
    let mut bytes = Vec::new();
    use std::io::Read;
    linked.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"disk");
    symlink("source", root_path(&storage).join("source-link")).unwrap();
    symlink("captures", root_path(&storage).join("parent-link")).unwrap();
    assert!(
        storage
            .link_file(Path::new("source-link"), Path::new("captures/escape"))
            .is_err()
    );
    assert!(
        storage
            .link_file(Path::new("source"), Path::new("parent-link/escape"))
            .is_err()
    );
}

#[test]
fn owned_child_receives_storage_at_the_stable_child_descriptor() {
    let storage = Arc::new(RuntimeStorage::scratch());
    storage.create_dir(Path::new("nested")).unwrap();
    storage
        .open_file(Path::new("nested/data"), StorageFileMode::CreateNew)
        .unwrap()
        .write_all(b"owned storage")
        .unwrap();
    let second = Arc::new(RuntimeStorage::scratch());
    second.create_dir(Path::new("nested")).unwrap();
    second
        .open_file(Path::new("nested/data"), StorageFileMode::CreateNew)
        .unwrap()
        .write_all(b"second storage")
        .unwrap();
    let owners = [
        storage.process_owner().unwrap(),
        second.process_owner().unwrap(),
    ];
    drop(storage);
    drop(second);

    let jobs: Vec<_> = owners
        .into_iter()
        .map(|owner| {
            std::thread::spawn(move || {
                let mut command = nestlet_vmm::ProcessCommand::new(Path::new("/bin/cat"));
                command.arguments.push(
                    format!(
                        "/proc/self/fd/{}/nested/data",
                        RuntimeStorage::CHILD_ROOT_FD
                    )
                    .into(),
                );
                command.stdout = nestlet_vmm::ProcessRedirect::Pipe;
                owner.spawn(command).unwrap().wait_with_output().unwrap()
            })
        })
        .collect();
    for (job, expected) in jobs
        .into_iter()
        .zip([b"owned storage".as_slice(), b"second storage"])
    {
        let output = job.join().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, expected);
    }
}

#[test]
fn a_data_directory_is_created_private_and_an_unsafe_one_is_refused_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state/nestlet/sdk");
    drop(RuntimeStorage::open(&path).unwrap());
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!(mode(&path), 0o700);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
    let error = RuntimeStorage::open(&path).unwrap_err().to_string();
    assert!(error.contains(path.to_str().unwrap()), "{error}");
    assert!(error.contains("other users can access it"), "{error}");
    assert_eq!(mode(&path), 0o750);

    let error = RuntimeStorage::open(Path::new("relative")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(!Path::new("relative").exists());
}

#[test]
fn a_session_goes_with_its_runtime_and_leaves_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sdk");
    let first = RuntimeStorage::open(&path).unwrap();
    let second = RuntimeStorage::open(&path).unwrap();
    assert_ne!(first.session(), second.session());
    first.create_dir_all(Path::new("images")).unwrap();
    for storage in [&first, &second] {
        storage
            .create_dir(&storage.session().join("store"))
            .unwrap();
    }
    // A copied directory keeps its mode, even one that forbids removing what it holds.
    let copy = path.join(first.session()).join("copy");
    fs::create_dir(&copy).unwrap();
    fs::write(copy.join("file"), b"x").unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o500)).unwrap();
    let gone = path.join(first.session());
    first.end_session().unwrap();
    assert!(!gone.exists());
    first.end_session().unwrap();
    drop(first);
    assert!(path.join(second.session()).join("store").is_dir());
    assert!(path.join("images").is_dir());
}

#[test]
fn the_next_runtime_removes_the_files_of_a_killed_one() {
    const CHILD: &str = "NESTLET_STORAGE_SIGKILL_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let storage = RuntimeStorage::open(Path::new(&path)).unwrap();
        storage
            .open_file(&storage.session().join("disk"), StorageFileMode::CreateNew)
            .unwrap();
        println!("SESSION={}", storage.session().display());
        std::io::stdout().flush().unwrap();
        loop {
            std::thread::park();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sdk");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "runtime_storage::tests::the_next_runtime_removes_the_files_of_a_killed_one",
            "--nocapture",
        ])
        .env(CHILD, &path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let session = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .find_map(|line| Some(path.join(line.ok()?.split_once("SESSION=")?.1)))
        .expect("the child reports its session");
    assert!(session.join("disk").is_file());
    drop(RuntimeStorage::open(&path).unwrap());
    assert!(session.join("disk").is_file(), "a live session was removed");
    child.kill().unwrap();
    child.wait().unwrap();
    drop(RuntimeStorage::open(&path).unwrap());
    assert!(!session.exists());
}
