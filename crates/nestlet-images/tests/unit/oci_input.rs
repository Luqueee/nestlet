use super::*;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_file as symlink;

#[test]
fn bounded_copy_rejects_growth_and_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let layout = temp.path().join("source");
    fs::create_dir_all(layout.join("blobs/sha256")).unwrap();
    fs::write(layout.join("oci-layout"), b"layout").unwrap();
    fs::write(layout.join("index.json"), b"index").unwrap();
    let name = "a".repeat(64);
    fs::write(layout.join("blobs/sha256").join(&name), b"layer").unwrap();
    let copied = temp.path().join("copied");
    assert_eq!(
        stage(
            &layout,
            &copied,
            InputLimits {
                bytes: 16,
                blobs: 1
            }
        )
        .unwrap(),
        16
    );
    assert_eq!(
        fs::read(copied.join("blobs/sha256").join(&name)).unwrap(),
        b"layer"
    );
    assert!(matches!(
        stage(
            &layout,
            &temp.path().join("too-small"),
            InputLimits {
                bytes: 15,
                blobs: 1
            }
        ),
        Err(OciError::Limit { .. })
    ));
    assert!(matches!(
        stage(
            &layout,
            &temp.path().join("too-many"),
            InputLimits {
                bytes: 100,
                blobs: 0
            }
        ),
        Err(OciError::Limit { .. })
    ));
    fs::remove_file(layout.join("blobs/sha256").join(&name)).unwrap();
    symlink(
        layout.join("index.json"),
        layout.join("blobs/sha256").join(&name),
    )
    .unwrap();
    assert!(
        stage(
            &layout,
            &temp.path().join("symlink"),
            InputLimits::default()
        )
        .is_err()
    );
}
