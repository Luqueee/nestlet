use super::*;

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
    let failure = check_input_space(required - 1, 1024).unwrap_err();
    assert!(failure.to_string().contains("insufficient"));
    assert!(failure.to_string().contains("available"));
    check_input_space(required, 1024).unwrap();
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
    check_input_space(64 * 1024 * 1024 + 28, bytes).unwrap();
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
