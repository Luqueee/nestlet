use super::*;

#[test]
fn backend_configuration_is_explicit_and_strict() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let base = serde_json::json!({
        "socket": "/tmp/host.sock",
        "assets": {
            "kernel": "/kernel", "initramfs": "/initramfs",
            "boot_image": "/boot", "blank_disk": "/blank", "cache_dir": "/cache"
        },
        "backend": { "kind": "qemu", "qemu": "/bin/true", "qemu_img": "/bin/true" },
        "images": { "image": "/image" },
        "lease_ms": 3000, "max_records": 3, "max_active": 2
    });
    let load = |value: &serde_json::Value| {
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        Config::load(&path)
    };
    assert!(load(&base).is_ok());
    let mut defaults = base.clone();
    defaults["backend"] = serde_json::json!({ "kind": "qemu" });
    assert!(load(&defaults).is_ok());
    for (field, value) in [
        ("backend", serde_json::Value::Null),
        ("kind", serde_json::json!("unknown")),
        ("qemu", serde_json::json!("/bin/true")),
        ("qemu_img", serde_json::json!("/bin/true")),
        ("extra", serde_json::json!(true)),
    ] {
        let mut config = base.clone();
        match field {
            "backend" => {
                config.as_object_mut().unwrap().remove("backend");
            }
            "kind" => config["backend"]["kind"] = value,
            "qemu" | "qemu_img" => config["assets"][field] = value,
            _ => config["backend"][field] = value,
        }
        let error = match load(&config) {
            Ok(_) => panic!("accepted {field}"),
            Err(error) => error,
        };
        let expected = if field == "kind" { "unknown" } else { field };
        assert!(error.to_string().contains(expected), "{field}: {error}");
    }
}

#[test]
fn the_vz_backend_takes_one_required_helper_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let config = |backend: serde_json::Value| {
        let value = serde_json::json!({
            "socket": "/tmp/host.sock",
            "assets": {
                "kernel": "/kernel", "initramfs": "/initramfs",
                "boot_image": "/boot", "blank_disk": "/blank", "cache_dir": "/cache"
            },
            "backend": backend,
            "images": { "image": "/image" },
            "lease_ms": 3000, "max_records": 3, "max_active": 2
        });
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        Config::load(&path)
    };
    assert!(config(serde_json::json!({ "kind": "vz", "helper": "/h" })).is_ok());
    for (backend, expected) in [
        (serde_json::json!({ "kind": "vz" }), "helper"),
        (
            serde_json::json!({ "kind": "vz", "helper": "/h", "qemu": "/q" }),
            "qemu",
        ),
        (
            serde_json::json!({ "kind": "vz", "helper": "/h", "extra": 1 }),
            "extra",
        ),
        (
            serde_json::json!({ "kind": "qemu", "helper": "/h" }),
            "helper",
        ),
    ] {
        let error = config(backend.clone())
            .err()
            .unwrap_or_else(|| panic!("accepted {backend}"));
        assert!(error.to_string().contains(expected), "{backend}: {error}");
    }
    assert!(config(serde_json::json!({ "kind": "vz", "helper": "/h", "guest": "linux" })).is_ok());
    assert!(
        config(serde_json::json!({
            "kind": "vz", "helper": "/h", "guest": "macos", "bundle": "/bundle"
        }))
        .is_ok()
    );
    for (backend, expected) in [
        (
            serde_json::json!({ "kind": "vz", "helper": "/h", "guest": "macos" }),
            "needs a bundle",
        ),
        (
            serde_json::json!({ "kind": "vz", "helper": "/h", "bundle": "/bundle" }),
            "only valid with the vz macOS guest",
        ),
        (
            serde_json::json!({
                "kind": "vz", "helper": "/h", "guest": "linux", "bundle": "/bundle"
            }),
            "only valid with the vz macOS guest",
        ),
        (
            serde_json::json!({ "kind": "vz", "helper": "/h", "guest": "windows" }),
            "windows",
        ),
    ] {
        let error = config(backend.clone())
            .err()
            .unwrap_or_else(|| panic!("accepted {backend}"));
        assert!(error.to_string().contains(expected), "{backend}: {error}");
    }
    let assets = || Assets {
        kernel: "/kernel".into(),
        initramfs: "/initramfs".into(),
        boot_image: "/boot".into(),
        blank_disk: "/blank".into(),
        cache_dir: "/cache".into(),
        mkfs_ext4: None,
    };
    let error = assets()
        .into_host(Backend::Vz {
            helper: "relative".into(),
            guest: Guest::Linux,
            bundle: None,
        })
        .unwrap_err();
    assert!(error.to_string().contains("absolute"), "{error}");
    let error = assets()
        .into_host(Backend::Vz {
            helper: "/h".into(),
            guest: Guest::MacOs,
            bundle: Some("relative".into()),
        })
        .unwrap_err();
    assert!(error.to_string().contains("absolute"), "{error}");
}

#[tokio::test]
async fn control_socket_requires_private_directory_and_never_replaces_a_listener() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(bind(&path).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(!path.exists());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let _listener = bind(&path).unwrap();
    let info = fs::symlink_metadata(&path).unwrap();
    assert_eq!(info.mode() & 0o7777, 0o600);
    assert_eq!(bind(&path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    assert_eq!(fs::symlink_metadata(&path).unwrap().ino(), info.ino());
}
