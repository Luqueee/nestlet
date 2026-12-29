use super::*;
#[cfg(target_os = "linux")]
use crate::test_support::set_mode;
use crate::test_support::symlink;
#[cfg(target_os = "linux")]
use std::process::{Child, Stdio};

#[cfg(target_os = "linux")]
#[test]
fn volatile_cache_rejects_overlap_and_symlink_escape() {
    let storage = Arc::new(crate::RuntimeStorage::scratch());
    storage.create_dir_all(Path::new("layout/nested")).unwrap();
    storage.create_dir_all(Path::new("cache")).unwrap();
    let owner = storage.process_owner().unwrap();
    let backend =
        crate::QemuBackend::new("unused".into(), "unused".into()).with_process_owner(owner);
    let config = WorkspaceConfig {
        backend: Arc::new(backend),
        platform: Platform::LINUX_X86_64,
        resources: crate::MachineResources::default(),
        kernel: "unused".into(),
        initramfs: "unused".into(),
        firmware: None,
        base_image: "unused".into(),
        run_root: None,
        network: None,
        filesystems: Vec::new(),
        proxy: None,
        startup_timeout: Duration::from_secs(1),
        shutdown_timeout: Duration::from_secs(1),
    };
    let layout = storage.logical_path(Path::new("layout")).unwrap();
    let nested = storage.logical_path(Path::new("layout/nested")).unwrap();
    let cache = storage.logical_path(Path::new("cache")).unwrap();
    assert!(validate_cache_location(&config, &layout, &cache).is_ok());
    assert!(validate_cache_location(&config, &layout, &nested).is_err());
    let link = storage.logical_path(Path::new("link")).unwrap();
    symlink("cache", &link).unwrap();
    assert!(validate_cache_location(&config, &layout, &link).is_err());
}

#[test]
fn input_staging_is_local_and_cleaned_up() {
    let parent = tempfile::tempdir().unwrap();
    let mut input = InputDirectory::new(parent.path()).unwrap();
    assert_eq!(input.path().parent(), Some(parent.path()));
    assert!(
        input
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".nestlet-")
    );
    let path = input.path().to_owned();
    input.close().unwrap();
    assert!(!path.exists());
    assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
}

#[test]
fn insufficient_space_is_reported_before_copying() {
    let required = 2 * 1024 + 64 * 1024 * 1024;
    let failure = check_input_space(required - 1, 1024, 2).unwrap_err();
    assert!(failure.to_string().contains("insufficient"));
    assert!(failure.to_string().contains("available"));
    check_input_space(required, 1024, 2).unwrap();
}

#[test]
fn tiny_layout_does_not_require_the_default_limit_in_free_space() {
    let layout = tempfile::tempdir().unwrap();
    fs::create_dir_all(layout.path().join("blobs/sha256")).unwrap();
    fs::write(layout.path().join("oci-layout"), b"small").unwrap();
    fs::write(layout.path().join("index.json"), b"index").unwrap();
    fs::write(
        layout.path().join("blobs/sha256").join("a".repeat(64)),
        b"blob",
    )
    .unwrap();
    let bytes = input_size(layout.path(), InputLimits::default()).unwrap();
    assert_eq!(bytes, 14);
    check_input_space(64 * 1024 * 1024 + 28, bytes, 2).unwrap();
}

#[test]
fn staging_links_blobs_and_leaves_what_it_cannot_link_to_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let layout = dir.path().join("layout");
    let blobs = layout.join("blobs/sha256");
    fs::create_dir_all(&blobs).unwrap();
    fs::write(layout.join("oci-layout"), b"small").unwrap();
    fs::write(layout.join("index.json"), b"index").unwrap();
    let blob = "a".repeat(64);
    fs::write(blobs.join(&blob), b"blob").unwrap();
    let staged = dir.path().join("staged");
    let inode = |path: PathBuf| sys::path_id(&path).unwrap();

    let bytes = stage_links(&layout, &staged, InputLimits::default()).unwrap();
    assert_eq!(bytes, Some(14));
    assert_eq!(
        inode(staged.join("blobs/sha256").join(&blob)),
        inode(blobs.join(&blob))
    );
    assert_ne!(
        inode(staged.join("index.json")),
        inode(layout.join("index.json"))
    );
    fs::remove_dir_all(&staged).unwrap();
    assert_eq!(fs::read(blobs.join(&blob)).unwrap(), b"blob");

    for limits in [
        InputLimits {
            bytes: 13,
            ..Default::default()
        },
        InputLimits {
            blobs: 0,
            ..Default::default()
        },
    ] {
        assert_eq!(stage_links(&layout, &staged, limits).unwrap(), None);
        assert!(!staged.exists());
    }
    fs::write(blobs.join("not-a-digest"), b"x").unwrap();
    assert_eq!(
        stage_links(&layout, &staged, InputLimits::default()).unwrap(),
        None
    );
    fs::remove_file(blobs.join("not-a-digest")).unwrap();
    symlink(blobs.join(&blob), blobs.join("b".repeat(64))).unwrap();
    assert_eq!(
        stage_links(&layout, &staged, InputLimits::default()).unwrap(),
        None
    );
    assert!(!staged.exists());
}

#[test]
fn cleanup_preserves_owned_directory_after_identity_mismatch_and_retries() {
    let parent = tempfile::tempdir().unwrap();
    let input = InputDirectory::new(parent.path()).unwrap();
    let original = input.path().to_owned();
    let moved = original.with_extension("moved");
    fs::write(original.join("owned"), b"owned").unwrap();
    fs::rename(&original, &moved).unwrap();
    fs::create_dir(&original).unwrap();
    fs::write(original.join("other"), b"other").unwrap();
    let mut failure = error("preparation failed", Some(input));
    assert!(failure.retry_cleanup().is_err());
    assert_eq!(fs::read(original.join("other")).unwrap(), b"other");
    fs::remove_dir_all(&original).unwrap();
    fs::rename(&moved, &original).unwrap();
    failure.retry_cleanup().unwrap();
    assert!(!original.exists());
}

fn prepare_with_builder(
    dir: &Path,
    mkfs: &Path,
    startup_timeout: Duration,
) -> Result<(), GuestOciError> {
    let layout = dir.join("layout");
    fs::create_dir_all(layout.join("blobs/sha256")).unwrap();
    fs::write(layout.join("oci-layout"), b"small").unwrap();
    fs::write(layout.join("index.json"), b"index").unwrap();
    let destination = dir.join("output.qcow2");
    let base = dir.join("base.qcow2");
    let config = WorkspaceConfig {
        backend: Arc::new(crate::QemuBackend::new("unused".into(), "unused".into())),
        platform: Platform::LINUX_X86_64,
        resources: crate::MachineResources::default(),
        kernel: "unused".into(),
        initramfs: "unused".into(),
        firmware: None,
        base_image: base.clone(),
        run_root: None,
        network: None,
        filesystems: Vec::new(),
        proxy: None,
        startup_timeout,
        shutdown_timeout: Duration::from_secs(5),
    };
    prepare_guest_oci(
        config,
        GuestOciPreparation {
            layout: &layout,
            output_base: &base,
            destination: &destination,
            mkfs_ext4: mkfs,
            input_limits: InputLimits::default(),
            oci_limits: OciLimits::default(),
            materialize_limits: MaterializeLimits::default(),
            execution_timeout: Duration::from_secs(5),
        },
    )
}

#[test]
fn a_failed_filesystem_builder_cleans_up_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let failing = if cfg!(windows) { "where.exe" } else { "false" };
    let error =
        prepare_with_builder(dir.path(), Path::new(failing), Duration::from_secs(5)).unwrap_err();
    assert!(error.cause.contains("mkfs.ext4 exited"), "{error}");
    assert!(error.cleanup.is_none(), "{error}");
    assert!(!dir.path().join("output.qcow2").exists());
    assert_eq!(
        fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>(),
        [std::ffi::OsStr::new("layout")]
    );
}

#[test]
fn a_missing_filesystem_builder_cleans_up_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let error = prepare_with_builder(
        dir.path(),
        &dir.path().join("missing-mkfs"),
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert!(error.cause.contains("start mkfs.ext4"), "{error}");
    assert!(error.cleanup.is_none(), "{error}");
    assert!(!dir.path().join("output.qcow2").exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(target_os = "linux")]
fn sleeping_builder(dir: &Path) -> PathBuf {
    let builder = dir.join("mkfs");
    fs::write(
        &builder,
        "#!/bin/sh\nprintf '%s' $$ > \"${0%/*}/pid\"\nexec /bin/sleep 300\n",
    )
    .unwrap();
    set_mode(&builder, 0o700);
    builder
}

#[cfg(target_os = "linux")]
fn wait_for_builder(dir: &Path) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(pid) = fs::read_to_string(dir.join("pid"))
            .ok()
            .and_then(|value| value.parse().ok())
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "mkfs did not publish its pid");
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn filesystem_builder_owner_process() {
    let Some(dir) = std::env::var_os("NESTLET_MKFS_OWNER_TEST").map(PathBuf::from) else {
        return;
    };
    let _ = prepare_with_builder(&dir, &dir.join("mkfs"), Duration::from_secs(60));
}

#[cfg(target_os = "linux")]
#[test]
fn filesystem_builder_dies_when_owner_is_killed() {
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = tempfile::tempdir().unwrap();
    sleeping_builder(dir.path());
    let mut owner = KillOnDrop(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "guest_oci::tests::filesystem_builder_owner_process",
            ])
            .env("NESTLET_MKFS_OWNER_TEST", dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let pid = wait_for_builder(dir.path());
    owner.0.kill().unwrap();
    owner.0.wait().unwrap();

    let alive = || {
        fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit(')')
                .next()
                .unwrap_or("")
                .trim_start()
                .starts_with('Z')
        })
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    if alive() {
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        panic!("mkfs survived its owner");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn timed_out_filesystem_builder_is_reaped_and_input_is_cleaned() {
    let dir = tempfile::tempdir().unwrap();
    let builder = sleeping_builder(dir.path());
    let error = prepare_with_builder(dir.path(), &builder, Duration::from_secs(5)).unwrap_err();
    assert!(error.cause.contains("mkfs.ext4 timed out"), "{error}");
    assert!(error.cleanup.is_none(), "{error}");
    let pid = wait_for_builder(dir.path());
    let reaped = !Path::new(&format!("/proc/{pid}")).exists();
    if !reaped {
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
    assert!(reaped, "mkfs was not reaped");
    assert!(!dir.path().join("output.qcow2").exists());
    let mut entries = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    entries.sort();
    assert_eq!(
        entries,
        ["layout", "mkfs", "pid"].map(std::ffi::OsString::from)
    );
}

#[test]
fn the_input_disk_is_a_whole_number_of_mebibytes() {
    for bytes in [0, 1, 511, 513, 1_000_003, 4 * 1024 * 1024 + 7] {
        let size = input_disk_size(bytes, 3).unwrap();
        assert_eq!(size % (1024 * 1024), 0, "{bytes}");
        // Never smaller than the room it was computed to give the image.
        assert!(size >= 3 * 16384 + 2 * bytes + 64 * 1024 * 1024, "{bytes}");
    }
    assert_eq!(input_disk_size(u64::MAX, 1), None);
}
