//! Needs unprivileged user namespaces and overlayfs; skips (loudly) where the kernel or the
//! distribution refuses them, as the GitHub runners do.
use std::process::Command;

#[test]
fn a_command_sees_its_own_pid_namespace_and_never_changes_the_store() {
    if !Command::new("unshare")
        .args(["-Urm", "true"])
        .status()
        .is_ok_and(|s| s.success())
    {
        eprintln!("SKIPPED: unprivileged user namespaces are not available here");
        return;
    }
    let base = std::env::temp_dir().join(format!("rig-test.{}", std::process::id()));
    // Prepared stores live below a long content-addressed path; Unix sockets still need a short TMPDIR.
    let store = base.join("x".repeat(100)).join("store");
    std::fs::create_dir_all(store.join("dir")).unwrap();
    std::fs::write(store.join("keep"), "original").unwrap();
    let cache = base.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nestlet-rig"))
        .args(["sandbox", "--", "sh", "-c"])
        .arg(
            r#"[ "$(cat /proc/1/comm)" = nestlet-rig ] || exit 3
            touch "$NESTLET_SYSTEM_DISK_STORE/new" && echo changed > "$NESTLET_SYSTEM_DISK_STORE/keep" || exit 4
            mkdir "$NESTLET_SYSTEM_DISK_STORE/images/made" && [ "$NESTLET_IMAGE_DIR" = "$NESTLET_SYSTEM_DISK_STORE/images" ] || exit 5
            [ "${#TMPDIR}" -lt 70 ] || exit 6
            touch "$TMPDIR/disk" && ln "$TMPDIR/disk" "$NESTLET_CACHE_DIR/disk" || exit 8
            echo "$SBX_SCRATCH"; exit 7"#,
        )
        .env("NESTLET_SYSTEM_DISK_STORE", &store)
        .env("NESTLET_CACHE_DIR", &cache)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(7), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(store.join("keep")).unwrap(),
        "original"
    );
    let mut names: Vec<_> = std::fs::read_dir(&store)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["dir", "keep"], "the store gained or lost entries");
    let scratch = String::from_utf8(output.stdout).unwrap();
    assert!(
        !std::path::Path::new(scratch.trim()).exists(),
        "scratch left behind"
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn standalone_store_uses_a_short_path_without_relocating_backed_chains() {
    if !Command::new("unshare")
        .args(["-Urm", "true"])
        .status()
        .is_ok_and(|s| s.success())
    {
        eprintln!("SKIPPED: unprivileged user namespaces are not available here");
        return;
    }
    let base = std::env::temp_dir().join(format!("rig-path-test.{}", std::process::id()));
    let store = base.join("x".repeat(100)).join("store");
    std::fs::create_dir_all(store.join("disks")).unwrap();
    let manifest = store.join("disks/base.json");
    let cache = base.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    for (json, expected) in [
        (r#"{"parent":null}"#, "short"),
        (r#"{"parent":"parent"}"#, "original"),
    ] {
        std::fs::write(&manifest, json).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_nestlet-rig"))
            .args(["sandbox", "--", "sh", "-c"])
            .arg(r#"touch "$TMPDIR/disk" && ln "$TMPDIR/disk" "$NESTLET_CACHE_DIR/disk" || exit 8
                if [ "$NESTLET_SYSTEM_DISK_STORE" = "$SBX_SCRATCH/lab" ]; then echo short; else echo original; fi"#)
            .env("NESTLET_SYSTEM_DISK_STORE", &store)
            .env("NESTLET_SYSTEM_DISK_ID", "base")
            .env_remove("NESTLET_BUILD_DISK_ID")
            .env("NESTLET_CACHE_DIR", &cache)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), json);
    }
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_overlay_work_directory_with_mode_000_is_removed() {
    let dir = std::env::temp_dir().join(format!("rig-force.{}", std::process::id()));
    std::fs::create_dir_all(dir.join("work/work")).unwrap();
    std::fs::write(dir.join("work/work/file"), "x").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        dir.join("work/work"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    std::fs::set_permissions(dir.join("work"), std::fs::Permissions::from_mode(0o000)).unwrap();
    nestlet_rig::sandbox::force_remove(&dir);
    assert!(!dir.exists());
}
