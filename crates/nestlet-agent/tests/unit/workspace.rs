use super::*;

fn account_root(passwd: &str, group: &str) -> (std::path::PathBuf, CString) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "nestlet-identity-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc/passwd"), passwd).unwrap();
    std::fs::write(root.join("etc/group"), group).unwrap();
    let c = CString::new(root.to_str().unwrap()).unwrap();
    (root, c)
}

#[test]
fn identity_resolves_names_numbers_groups_and_root_from_the_given_root() {
    let (dir, root) = account_root(
        "root:x:0:0::/root:/bin/sh\napp:x:1000:1001::/home/app:/bin/sh\n",
        "root:x:0:\nstaff:x:1001:\nops:x:2000:app,other\nweb:x:3000:app\n",
    );
    // Empty means root; a name takes the account's group and its supplementary groups.
    assert_eq!(identity(&root, "").unwrap(), (0, 0, vec![]));
    assert_eq!(
        identity(&root, "app").unwrap(),
        (1000, 1001, vec![2000, 3000])
    );
    // A numeric user without an account keeps the default group 0 and no supplementary groups.
    assert_eq!(identity(&root, "4242").unwrap(), (4242, 0, vec![]));
    // An explicit group, by name or number, replaces the default and drops the supplementary ones.
    assert_eq!(identity(&root, "app:web").unwrap(), (1000, 3000, vec![]));
    assert_eq!(identity(&root, "app:77").unwrap(), (1000, 77, vec![]));
    for bad in ["nobody", "app:nogroup", "app:", ":1", "a:b:c"] {
        assert!(identity(&root, bad).is_err(), "{bad}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn identity_reads_only_beneath_the_given_root() {
    use std::os::unix::fs::symlink;
    let (dir, root) = account_root("app:x:1000:1000::/:/bin/sh\n", "");
    // A link out of the root is resolved inside it, so it cannot reveal a host-side account.
    std::fs::remove_file(dir.join("etc/passwd")).unwrap();
    symlink("/etc/passwd", dir.join("etc/passwd")).unwrap();
    assert!(identity(&root, "app").is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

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
