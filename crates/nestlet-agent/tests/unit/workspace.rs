use super::*;

#[test]
fn dns_initialization_preserves_resolver_and_confines_etc() {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("nestlet-dns-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let request = v3::ConfigureNetworkRequest {
        workspace_dns_ipv4: "192.0.2.53".into(),
    };
    let resolver = dns_resolver(&request).unwrap();
    assert!(
        dns_resolver(&v3::ConfigureNetworkRequest {
            workspace_dns_ipv4: "::1".into()
        })
        .is_err()
    );
    initialize_dns_at(&root, resolver).unwrap();
    assert_eq!(
        std::fs::read(root.join("etc/resolv.conf")).unwrap(),
        b"nameserver 192.0.2.53\n"
    );
    std::fs::write(root.join("etc/resolv.conf"), b"custom").unwrap();
    initialize_dns_at(&root, "192.0.2.53".parse().unwrap()).unwrap();
    assert_eq!(
        std::fs::read(root.join("etc/resolv.conf")).unwrap(),
        b"custom"
    );
    std::fs::remove_file(root.join("etc/resolv.conf")).unwrap();
    symlink("missing", root.join("etc/resolv.conf")).unwrap();
    initialize_dns_at(&root, "192.0.2.53".parse().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_link(root.join("etc/resolv.conf")).unwrap(),
        Path::new("missing")
    );
    std::fs::remove_dir_all(root.join("etc")).unwrap();
    std::fs::create_dir(root.join("actual")).unwrap();
    symlink("/actual", root.join("etc")).unwrap();
    initialize_dns_at(&root, "192.0.2.53".parse().unwrap()).unwrap();
    assert_eq!(
        std::fs::read(root.join("actual/resolv.conf")).unwrap(),
        b"nameserver 192.0.2.53\n"
    );
    std::fs::remove_file(root.join("etc")).unwrap();
    symlink("/definitely-outside-nestlet", root.join("etc")).unwrap();
    assert!(initialize_dns_at(&root, "192.0.2.53".parse().unwrap()).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn oversized_identity_and_metadata_files_are_rejected() {
    for (name, limit) in [
        ("passwd", IDENTITY_FILE_LIMIT),
        ("group", IDENTITY_FILE_LIMIT),
        ("metadata-size", METADATA_SIZE_LIMIT),
    ] {
        let path =
            std::env::temp_dir().join(format!("nestlet-read-limit-{}-{name}", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.set_len(limit + 1).unwrap();
        let error = read_bounded(&file, limit, name).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("{name} exceeds {limit} bytes"))
        );
        drop(file);
        std::fs::remove_file(path).unwrap();
    }
}
