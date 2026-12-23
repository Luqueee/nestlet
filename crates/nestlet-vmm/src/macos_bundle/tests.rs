use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "nestlet-bundle-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    /// Write the three files and a matching manifest.
    fn seal(&self) {
        fs::write(self.path(DISK_FILE), vec![7u8; 1024]).unwrap();
        fs::write(self.path(AUXILIARY_STORAGE_FILE), b"aux").unwrap();
        fs::write(self.path(HARDWARE_MODEL_FILE), b"hardware").unwrap();
        self.write_manifest(|_| ());
    }
    fn write_manifest(&self, edit: impl FnOnce(&mut serde_json::Value)) {
        let digest = |name: &str| sha256(File::open(self.path(name)).unwrap()).unwrap();
        let mut manifest = serde_json::json!({
            "version": 1,
            "files": {
                DISK_FILE: digest(DISK_FILE),
                AUXILIARY_STORAGE_FILE: digest(AUXILIARY_STORAGE_FILE),
                HARDWARE_MODEL_FILE: digest(HARDWARE_MODEL_FILE),
            },
            "guest_build": "26B131",
        });
        edit(&mut manifest);
        fs::write(self.path(MANIFEST_FILE), manifest.to_string()).unwrap();
    }
    fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rejected(dir: &Dir) -> String {
    verify(&dir.0).unwrap_err().to_string()
}

#[test]
fn a_matching_bundle_verifies_and_is_not_modified() {
    let dir = Dir::new();
    dir.seal();
    let before = dir.snapshot();
    let bundle = verify(&dir.0).unwrap();
    assert_eq!(bundle.disk(), dir.path(DISK_FILE));
    assert_eq!(bundle.auxiliary_storage(), dir.path(AUXILIARY_STORAGE_FILE));
    assert_eq!(bundle.hardware_model(), dir.path(HARDWARE_MODEL_FILE));
    assert_eq!(bundle.guest_build(), Some("26B131"));
    assert_eq!(bundle.agent_sha256(), None);
    assert_eq!(
        bundle.digest(),
        hex(&Sha256::digest(fs::read(dir.path(MANIFEST_FILE)).unwrap()))
    );
    assert_eq!(dir.snapshot(), before);
}

#[test]
fn a_missing_file_is_named() {
    for name in REQUIRED {
        let dir = Dir::new();
        dir.seal();
        fs::remove_file(dir.path(name)).unwrap();
        let error = verify(&dir.0).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains(name), "{error}");
    }
    let dir = Dir::new();
    assert_eq!(verify(&dir.0).unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_modified_file_is_named_and_left_alone() {
    for name in REQUIRED {
        let dir = Dir::new();
        dir.seal();
        let mut bytes = fs::read(dir.path(name)).unwrap();
        bytes[0] ^= 1;
        fs::write(dir.path(name), bytes).unwrap();
        let before = dir.snapshot();
        let message = rejected(&dir);
        assert!(
            message.contains(name) && message.contains("digest"),
            "{message}"
        );
        assert_eq!(dir.snapshot(), before);
    }
}

#[test]
fn an_unlisted_file_is_rejected() {
    let dir = Dir::new();
    dir.seal();
    fs::write(dir.path("extra.bin"), b"x").unwrap();
    assert!(rejected(&dir).contains("unlisted file extra.bin"));
}

#[test]
fn manifest_problems_are_rejected() {
    type Edit = fn(&mut serde_json::Value);
    let cases: [(&str, Edit); 6] = [
        ("unsupported manifest version 2", |m| {
            m["version"] = 2.into()
        }),
        ("unknown file other.bin", |m| {
            m["files"]["other.bin"] = "0".repeat(64).into();
        }),
        ("does not list auxiliary.bin", |m| {
            m["files"]
                .as_object_mut()
                .unwrap()
                .remove(AUXILIARY_STORAGE_FILE);
        }),
        ("not 64 lowercase hex digits", |m| {
            m["files"][DISK_FILE] = "ABC".into();
        }),
        ("manifest.json", |m| m["surprise"] = true.into()),
        ("not 64 lowercase hex digits", |m| {
            m["files"][HARDWARE_MODEL_FILE] = "A".repeat(64).into();
        }),
    ];
    for (expected, edit) in cases {
        let dir = Dir::new();
        dir.seal();
        dir.write_manifest(edit);
        let message = rejected(&dir);
        assert!(message.contains(expected), "{expected}: {message}");
    }

    let dir = Dir::new();
    dir.seal();
    fs::write(dir.path(MANIFEST_FILE), b"{ not json").unwrap();
    assert!(rejected(&dir).contains("manifest.json"));
    fs::write(dir.path(MANIFEST_FILE), vec![b' '; 70_000]).unwrap();
    assert!(rejected(&dir).contains("exceeds 64 KiB"));
}

#[test]
fn a_disk_the_framework_would_refuse_is_rejected() {
    let dir = Dir::new();
    dir.seal();
    fs::write(dir.path(DISK_FILE), vec![7u8; 1000]).unwrap();
    dir.write_manifest(|_| ());
    assert!(rejected(&dir).contains("multiple of 512"));
}

#[cfg(unix)]
#[test]
fn a_file_that_is_not_regular_is_rejected() {
    let dir = Dir::new();
    dir.seal();
    let target = std::env::temp_dir().join(format!(
        "nestlet-bundle-target-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&target, b"aux").unwrap();
    fs::remove_file(dir.path(AUXILIARY_STORAGE_FILE)).unwrap();
    std::os::unix::fs::symlink(&target, dir.path(AUXILIARY_STORAGE_FILE)).unwrap();
    // The content matches the manifest; only the link is refused.
    let message = rejected(&dir);
    fs::remove_file(&target).unwrap();
    assert!(
        message.contains("auxiliary.bin is not a regular file"),
        "{message}"
    );
}
