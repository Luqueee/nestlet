use super::*;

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
