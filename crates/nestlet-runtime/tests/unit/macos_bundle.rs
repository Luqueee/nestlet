use super::*;
use std::os::unix::fs::symlink;

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> FileEntry {
    fs::write(dir.join(name), bytes).unwrap();
    FileEntry {
        path: name.into(),
        size: bytes.len() as u64,
        sha256: sha(bytes),
    }
}

fn manifest(dir: &Path) -> Manifest {
    Manifest {
        version: 1,
        qemu_version: "QEMU emulator version 11.1.4".into(),
        machine: "q35".into(),
        cpu_model: "Skylake-Client".into(),
        smc_osk: "test-osk".into(),
        memory_mib: 6144,
        vcpus: 4,
        base_disk: write(dir, "base.raw", b"base"),
        golden_overlay: Some(write(dir, "golden.qcow2", b"golden")),
        loader_disk: write(dir, "oc.raw", b"loader"),
        firmware_code: write(dir, "code.fd", b"code"),
        firmware_vars: write(dir, "vars.fd", b"vars"),
        memory_state: Some(write(dir, "state.mapped", b"state")),
    }
}

fn save(dir: &Path, manifest: &Manifest) {
    fs::write(dir.join(MANIFEST), serde_json::to_vec(manifest).unwrap()).unwrap();
}

fn bundle() -> (tempfile::TempDir, Manifest) {
    let dir = tempfile::tempdir().unwrap();
    let manifest = manifest(dir.path());
    save(dir.path(), &manifest);
    (dir, manifest)
}

#[test]
fn a_consistent_bundle_opens_and_verifies() {
    let (dir, manifest) = bundle();
    let bundle = Bundle::open(dir.path()).unwrap();
    assert_eq!(bundle.manifest(), &manifest);
    bundle.verify_hashes().unwrap();
    bundle
        .check_qemu_version("QEMU emulator version 11.1.4")
        .unwrap();
}

#[test]
fn a_corrupted_file_of_the_same_size_fails_hash_verification_only() {
    let (dir, _) = bundle();
    fs::write(dir.path().join("base.raw"), b"bas3").unwrap();
    let bundle = Bundle::open(dir.path()).unwrap();
    assert!(matches!(
        bundle.verify_hashes(),
        Err(BundleError::HashMismatch {
            name: "base_disk",
            ..
        })
    ));
}

#[test]
fn a_truncated_or_missing_file_is_rejected_on_open() {
    let (dir, _) = bundle();
    fs::write(dir.path().join("vars.fd"), b"v").unwrap();
    assert!(matches!(
        Bundle::open(dir.path()),
        Err(BundleError::SizeMismatch {
            name: "firmware_vars",
            expected: 4,
            actual: 1
        })
    ));
    fs::remove_file(dir.path().join("state.mapped")).unwrap();
    fs::write(dir.path().join("vars.fd"), b"vars").unwrap();
    assert!(matches!(
        Bundle::open(dir.path()),
        Err(BundleError::Missing {
            name: "memory_state",
            ..
        })
    ));
}

#[test]
fn paths_that_leave_the_bundle_are_rejected() {
    for bad in ["../outside", "/etc/passwd", "a/../b", "", "./x"] {
        let (dir, mut manifest) = bundle();
        manifest.loader_disk.path = bad.into();
        save(dir.path(), &manifest);
        assert!(
            matches!(
                Bundle::open(dir.path()),
                Err(BundleError::UnsafePath {
                    name: "loader_disk",
                    ..
                })
            ),
            "{bad:?} was accepted"
        );
    }
}

#[test]
fn a_symlink_is_not_a_bundle_file() {
    let (dir, _) = bundle();
    let outside = dir.path().join("elsewhere");
    fs::write(&outside, b"base").unwrap();
    fs::remove_file(dir.path().join("base.raw")).unwrap();
    symlink(&outside, dir.path().join("base.raw")).unwrap();
    assert!(matches!(
        Bundle::open(dir.path()),
        Err(BundleError::Missing {
            name: "base_disk",
            ..
        })
    ));
}

#[test]
fn a_memory_state_without_its_disk_layer_is_rejected() {
    let (dir, mut manifest) = bundle();
    manifest.golden_overlay = None;
    save(dir.path(), &manifest);
    assert!(matches!(
        Bundle::open(dir.path()),
        Err(BundleError::Manifest(_))
    ));
    manifest.memory_state = None;
    save(dir.path(), &manifest);
    Bundle::open(dir.path()).unwrap();
}

#[test]
fn two_entries_cannot_share_a_file() {
    let (dir, mut manifest) = bundle();
    manifest.loader_disk = manifest.base_disk.clone();
    save(dir.path(), &manifest);
    assert!(matches!(
        Bundle::open(dir.path()),
        Err(BundleError::Manifest(_))
    ));
}

#[test]
fn a_different_qemu_build_is_named_in_the_error() {
    let (dir, _) = bundle();
    let error = Bundle::open(dir.path())
        .unwrap()
        .check_qemu_version("QEMU 12.0.0")
        .unwrap_err();
    let text = error.to_string();
    assert!(text.contains("11.1.4") && text.contains("12.0.0"), "{text}");
}

#[test]
fn unknown_fields_and_bad_digests_are_rejected() {
    let (dir, manifest) = bundle();
    let mut value = serde_json::to_value(&manifest).unwrap();
    value["surprise"] = true.into();
    fs::write(dir.path().join(MANIFEST), value.to_string()).unwrap();
    assert!(matches!(
        Bundle::open(dir.path()),
        Err(BundleError::Manifest(_))
    ));

    let mut manifest = manifest;
    manifest.base_disk.sha256 = manifest.base_disk.sha256.to_uppercase();
    save(dir.path(), &manifest);
    assert!(matches!(
        Bundle::open(dir.path()),
        Err(BundleError::Manifest(_))
    ));
}
