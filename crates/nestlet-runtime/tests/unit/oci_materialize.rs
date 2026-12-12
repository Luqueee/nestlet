use super::*;

#[test]
fn staging_with_restrictive_modes_is_still_removed() {
    let parent = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new().tempdir_in(parent.path()).unwrap();
    let path = stage.path().to_path_buf();
    let nested = path.join("root/a/b");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("file"), b"x").unwrap();
    for dir in [&nested, &path.join("root/a"), &path.join("root")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o500)).unwrap();
    }
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o000)).unwrap();
    remove_stage(stage).unwrap();
    assert!(!path.exists());
}

fn verified() -> VerifiedOci {
    VerifiedOci {
        manifest_digest: "sha256:x".into(),
        config: serde_json::Value::Null,
        layer_count: 1,
    }
}

#[test]
fn cleanup_failure_after_publication_names_the_published_destination() {
    let dest = Path::new("/out/rootfs");
    let failed = || Err(io::Error::other("busy"));
    let error = settle(Ok(verified()), failed(), dest).unwrap_err();
    match &error {
        OciError::PublishedCleanup { destination, .. } => assert_eq!(destination, dest),
        other => panic!("{other}"),
    }
    assert!(error.to_string().contains("/out/rootfs"));
    // A failure before publication stays a plain failure and keeps both causes.
    let error = settle(Err(malformed("x", "y")), failed(), dest).unwrap_err();
    assert!(!matches!(error, OciError::PublishedCleanup { .. }));
    assert!(error.to_string().contains("busy"));
    assert!(settle(Ok(verified()), Ok(()), dest).is_ok());
}
