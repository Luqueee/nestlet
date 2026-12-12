use super::*;

#[test]
fn verified_metadata_is_bounded_and_never_replaces_existing_file() {
    let directory = tempfile::tempdir().unwrap();
    let image = VerifiedOci {
        manifest_digest: format!("sha256:{}", "a".repeat(64)),
        config: serde_json::json!({"config": {"Env": ["X=one"], "User": "42"}}),
        layer_count: 1,
    };
    save_metadata(directory.path(), &image, 1024).unwrap();
    let path = directory.path().join("nestlet-oci-metadata.json");
    let bytes = fs::read(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["manifest_digest"], image.manifest_digest);
    assert_eq!(saved["config"], image.config);
    assert!(save_metadata(directory.path(), &image, 1024).is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);

    let limited = tempfile::tempdir().unwrap();
    let oversized = VerifiedOci {
        config: serde_json::json!({"value": "x".repeat(1024)}),
        ..image
    };
    assert!(save_metadata(limited.path(), &oversized, 0).is_err());
}
