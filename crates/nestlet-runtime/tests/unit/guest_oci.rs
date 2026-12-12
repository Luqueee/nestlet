use super::*;

#[test]
fn cleanup_preserves_owned_directory_after_identity_mismatch_and_retries() {
    let input = InputDirectory::new().unwrap();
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
