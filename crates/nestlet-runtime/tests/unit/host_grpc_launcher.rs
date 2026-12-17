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
fn lease_and_capacity_default_and_stay_range_checked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let image = dir.path().join("image");
    fs::create_dir(&image).unwrap();
    let base = serde_json::json!({
        "socket": "/tmp/host.sock",
        "assets": {
            "kernel": "/kernel", "initramfs": "/initramfs",
            "boot_image": "/boot", "blank_disk": "/blank", "cache_dir": "/cache"
        },
        "backend": { "kind": "qemu" },
        "images": { "image": image }
    });
    let load = |value: &serde_json::Value| {
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        Config::load(&path)
    };
    let config = load(&base).unwrap();
    config.validate_host().unwrap();
    assert_eq!(
        (config.lease_ms, config.max_records, config.max_active),
        (3000, 128, 16)
    );
    let mut explicit = base.clone();
    explicit["lease_ms"] = serde_json::json!(5000);
    explicit["max_records"] = serde_json::json!(8);
    explicit["max_active"] = serde_json::json!(2);
    let config = load(&explicit).unwrap();
    assert_eq!(
        (config.lease_ms, config.max_records, config.max_active),
        (5000, 8, 2)
    );
    for (field, value) in [
        ("lease_ms", 999),
        ("lease_ms", 300_001),
        ("max_records", 0),
        ("max_records", 1_025),
        ("max_active", 0),
        ("max_active", 65),
    ] {
        let mut config = base.clone();
        config[field] = serde_json::json!(value);
        let error = load(&config).unwrap().validate_host().unwrap_err();
        assert!(
            error.to_string().contains("out of range"),
            "{field} {error}"
        );
    }
    let mut empty = base.clone();
    empty.as_object_mut().unwrap().remove("images");
    let error = load(&empty).unwrap().validate_host().unwrap_err();
    assert!(
        error.to_string().contains("catalog requires image IDs"),
        "{error}"
    );
}

#[test]
fn the_system_section_is_optional_strict_and_qemu_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let base = serde_json::json!({
        "socket": "/tmp/host.sock",
        "assets": {
            "kernel": "/kernel", "initramfs": "/initramfs",
            "boot_image": "/boot", "blank_disk": "/blank", "cache_dir": "/cache"
        },
        "backend": { "kind": "qemu" },
        "images": { "image": "/image" },
        "lease_ms": 3000, "max_records": 3, "max_active": 2,
        "system": {
            "store": "/store",
            "firmware": { "code": "/code.fd", "vars_template": "/vars.fd" },
            "bridges": ["br0"],
            "max_machines": 4
        }
    });
    let load = |value: &serde_json::Value| {
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        Config::load(&path)
    };
    assert!(load(&base).is_ok());
    let mut without = base.clone();
    without.as_object_mut().unwrap().remove("system");
    assert!(load(&without).unwrap().system.is_none());
    let edits: [(&str, serde_json::Value); 7] = [
        ("store", "relative".into()),
        ("max_machines", 0.into()),
        ("max_machines", 65.into()),
        ("bridges", serde_json::json!(["br0", "br0"])),
        ("bridges", serde_json::json!(["not a bridge"])),
        (
            "firmware",
            serde_json::json!({ "code": "/c", "vars_template": "v" }),
        ),
        ("extra", true.into()),
    ];
    for (field, value) in edits {
        let mut config = base.clone();
        config["system"][field] = value;
        assert!(load(&config).is_err(), "accepted {field}");
    }
    let mut vz = base.clone();
    vz["backend"] = serde_json::json!({ "kind": "vz", "helper": "/helper" });
    let error = load(&vz).err().unwrap();
    assert!(error.to_string().contains("qemu"), "{error}");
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

#[test]
fn only_the_hosts_own_user_may_connect() {
    let host = 1000;
    assert!(peer_allowed(Some(host), host));
    assert!(!peer_allowed(Some(host + 1), host));
    assert!(!peer_allowed(Some(0), host), "root is not special");
    assert!(
        !peer_allowed(None, host),
        "unreadable credentials are refused"
    );
    assert!(peer_allowed(Some(0), 0));
}

#[tokio::test]
async fn a_peer_of_another_user_is_closed_before_a_request() {
    use tokio::io::AsyncReadExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let own = rustix::process::geteuid().as_raw();

    // The host's own user: the connection reaches the server.
    let mut served = std::pin::pin!(only_host_user(UnixListenerStream::new(listener), own));
    let mut client = UnixStream::connect(&path).await.unwrap();
    assert!(served.next().await.unwrap().is_ok());
    drop(client);

    // Another user (the host believes it runs as someone else): the stream drops the connection,
    // the client sees the end of the stream, and nothing is yielded to the server.
    let listener = UnixListener::bind(dir.path().join("other.sock")).unwrap();
    let mut served = std::pin::pin!(only_host_user(UnixListenerStream::new(listener), own + 1));
    client = UnixStream::connect(dir.path().join("other.sock"))
        .await
        .unwrap();
    let nothing = tokio::time::timeout(Duration::from_millis(300), served.next()).await;
    assert!(nothing.is_err(), "no connection may reach the server");
    let mut byte = [0u8; 1];
    assert_eq!(
        client.read(&mut byte).await.unwrap(),
        0,
        "the host closed it"
    );
}

fn system_config_with_faults(dir: &Path, faults: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "socket": "/tmp/host.sock",
        "assets": {
            "kernel": "/kernel", "initramfs": "/initramfs",
            "boot_image": "/boot", "blank_disk": "/blank", "cache_dir": "/cache"
        },
        "backend": { "kind": "qemu" },
        "images": { "image": dir },
        "system": {
            "store": "/store",
            "firmware": { "code": "/code", "vars_template": "/vars" },
            "faults": faults,
        },
    })
}

fn load_value(dir: &Path, value: &serde_json::Value) -> io::Result<Config> {
    let path = dir.join("config.json");
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    Config::load(&path)
}

#[cfg(not(feature = "fault-injection"))]
#[test]
fn a_host_without_the_feature_refuses_a_faults_section_before_it_serves() {
    let dir = tempfile::tempdir().unwrap();
    let config = load_value(
        dir.path(),
        &system_config_with_faults(
            dir.path(),
            serde_json::json!({"qemu_terminate": {"mode": "ignore"}}),
        ),
    )
    .unwrap();
    let error = config.validate_host().unwrap_err();
    assert!(
        error.to_string().contains("not compiled into this host"),
        "{error}"
    );
    // `faults: null` is no section.
    let none = load_value(
        dir.path(),
        &system_config_with_faults(dir.path(), serde_json::Value::Null),
    )
    .unwrap();
    none.validate_host().unwrap();
}

#[cfg(feature = "fault-injection")]
#[test]
fn a_fault_host_refuses_an_invalid_section_at_load_or_validation() {
    let dir = tempfile::tempdir().unwrap();
    let load = |faults| load_value(dir.path(), &system_config_with_faults(dir.path(), faults));
    assert!(load(serde_json::json!({"cleanup": {"step": "boot", "mode": "fail"}})).is_err());
    let delayless =
        load(serde_json::json!({"cleanup": {"step": "processes", "mode": "delay"}})).unwrap();
    assert!(delayless.validate_host().is_err());
    let good = load(serde_json::json!({"qemu_terminate": {"mode": "ignore", "times": 1}})).unwrap();
    good.validate_host().unwrap();
}
