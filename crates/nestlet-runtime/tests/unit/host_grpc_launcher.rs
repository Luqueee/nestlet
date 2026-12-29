use super::*;

#[test]
fn backend_configuration_is_explicit_and_strict() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let base = serde_json::json!({
        "socket": "/tmp/host.sock",
        "backend": { "kind": "qemu", "qemu": "/bin/true", "qemu_img": "/bin/true" },
        "lease_ms": 3000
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
        ("kind", serde_json::json!("unknown")),
        ("qemu", serde_json::json!("/bin/true")),
        ("qemu_img", serde_json::json!("/bin/true")),
        ("extra", serde_json::json!(true)),
    ] {
        let mut config = base.clone();
        match field {
            "kind" => config["backend"]["kind"] = value,
            "qemu" | "qemu_img" => config[field] = value,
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
    let base = serde_json::json!({
        "socket": "/tmp/host.sock",
        "backend": { "kind": "qemu" }
    });
    let load = |value: &serde_json::Value| {
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        Config::load(&path)
    };
    let config = load(&base).unwrap();
    config.validate_host().unwrap();
    assert_eq!(config.lease_ms, 3000);
    let mut explicit = base.clone();
    explicit["lease_ms"] = serde_json::json!(5000);
    let config = load(&explicit).unwrap();
    assert_eq!(config.lease_ms, 5000);
    for (field, value) in [("lease_ms", 999), ("lease_ms", 300_001)] {
        let mut config = base.clone();
        config[field] = serde_json::json!(value);
        let error = load(&config).unwrap().validate_host().unwrap_err();
        assert!(
            error.to_string().contains("out of range"),
            "{field} {error}"
        );
    }
    // The removed `images` map fails loudly and names where images come from now.
    let mut removed = base.clone();
    removed["images"] = serde_json::json!({ "image": "/image" });
    let error = load(&removed).err().expect("a removed field must fail");
    let text = error.to_string();
    assert!(
        text.contains("removed field `images`: use the image catalog")
            && text.contains("nestlet run <ref>"),
        "{error}"
    );
}

#[test]
fn every_field_is_optional_and_machine_fields_are_flat_and_strict() {
    let dir = tempfile::tempdir().unwrap();
    let load = |value: &serde_json::Value| load_value(dir.path(), value);
    let defaults = Config::parse(b"{}").unwrap();
    assert!(match defaults.backend {
        Backend::Vz {
            helper: None,
            guest: Guest::Linux,
            bundle: None,
        } => cfg!(target_os = "macos"),
        Backend::Qemu {
            qemu: None,
            qemu_img: None,
        } => !cfg!(target_os = "macos"),
        _ => false,
    });
    assert_eq!(defaults.max_machines, 4);
    assert_eq!(defaults.lease_ms, 3000);
    assert!(defaults.store.is_none() && defaults.registries.is_none() && defaults.nat);
    defaults.validate_host().unwrap();
    assert!(!Config::parse(br#"{"nat": false}"#).unwrap().nat);
    assert!(defaults.passt.is_none());
    let mut base = serde_json::json!({
        "socket": "/tmp/host.sock",
        "backend": { "kind": "qemu" },
        "store": absolute("/store"),
        "max_machines": 4
    });
    if !cfg!(windows) {
        base["firmware"] = serde_json::json!({ "code": "/code.fd", "vars_template": "/vars.fd" });
        base["bridges"] = serde_json::json!(["br0"]);
    }
    assert!(load(&base).is_ok());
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
        config[field] = value;
        assert!(load(&config).is_err(), "accepted {field}");
    }
}

#[test]
fn removed_fields_fail_naming_the_replacement() {
    let dir = tempfile::tempdir().unwrap();
    for (field, expected) in [
        ("assets", "nestlet daemon install"),
        ("system", "move its fields"),
        ("images", "image catalog"),
        ("default_image", "`alpine` and `/bin/sh`"),
        ("default_shell", "`alpine` and `/bin/sh`"),
    ] {
        let error = load_value(dir.path(), &serde_json::json!({ field: {} }))
            .err()
            .unwrap_or_else(|| panic!("accepted {field}"));
        let text = error.to_string();
        assert!(
            text.contains(&format!("removed field `{field}`")) && text.contains(expected),
            "{text}"
        );
    }
}

#[test]
fn the_vz_backend_takes_one_helper_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let config = |backend: serde_json::Value| {
        let value = serde_json::json!({
            "socket": "/tmp/host.sock",
            "backend": backend,
                "lease_ms": 3000
        });
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        Config::load(&path)
    };
    assert!(config(serde_json::json!({ "kind": "vz", "helper": "/h" })).is_ok());
    assert!(config(serde_json::json!({ "kind": "vz" })).is_ok());
    for (backend, expected) in [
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
    let host = |backend| {
        host_assets(
            install::GuestAssets {
                kernel: "/kernel".into(),
                initramfs: "/initramfs".into(),
                boot_image: "/boot".into(),
                blank_disk: "/blank".into(),
                firmware: None,
            },
            "/cache".into(),
            backend,
            None,
        )
    };
    let error = host(Backend::Vz {
        helper: Some("relative".into()),
        guest: Guest::Linux,
        bundle: None,
    })
    .unwrap_err();
    assert!(error.to_string().contains("absolute"), "{error}");
    let error = host(Backend::Vz {
        helper: Some("/h".into()),
        guest: Guest::MacOs,
        bundle: Some("relative".into()),
    })
    .unwrap_err();
    assert!(error.to_string().contains("absolute"), "{error}");
}

#[test]
fn a_host_refuses_fields_that_name_what_its_system_lacks() {
    let (kind, system) = if cfg!(windows) {
        ("qemu", "Windows")
    } else {
        ("vz", "macOS")
    };
    for (field, value) in [
        ("bridges", serde_json::json!(["br0"])),
        ("passt", absolute("/passt").into()),
        (
            "firmware",
            serde_json::json!({ "code": absolute("/c"), "vars_template": absolute("/v") }),
        ),
        ("build", serde_json::json!({ "disk_id": "builder" })),
    ] {
        let mut config = serde_json::json!({ "backend": { "kind": kind } });
        config[field] = value;
        let error = Config::parse(config.to_string().as_bytes())
            .err()
            .unwrap_or_else(|| panic!("accepted {field}"));
        let text = error.to_string();
        assert!(
            text.contains(&format!("field `{field}`"))
                && text.contains(&format!("not available on {system}")),
            "{text}"
        );
    }
}

fn system_config_with_faults(faults: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "socket": "/tmp/host.sock",
        "backend": { "kind": "qemu" },
        "store": absolute("/store"),
        "faults": faults,
    })
}

/// A path without a drive is not absolute on Windows.
fn absolute(path: &str) -> String {
    format!("{}{path}", if cfg!(windows) { "C:" } else { "" })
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
        &system_config_with_faults(serde_json::json!({"qemu_terminate": {"mode": "ignore"}})),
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
        &system_config_with_faults(serde_json::Value::Null),
    )
    .unwrap();
    none.validate_host().unwrap();
}

#[cfg(feature = "fault-injection")]
#[test]
fn a_fault_host_refuses_an_invalid_section_at_load_or_validation() {
    let dir = tempfile::tempdir().unwrap();
    let load = |faults| load_value(dir.path(), &system_config_with_faults(faults));
    assert!(load(serde_json::json!({"cleanup": {"step": "boot", "mode": "fail"}})).is_err());
    let delayless =
        load(serde_json::json!({"cleanup": {"step": "processes", "mode": "delay"}})).unwrap();
    assert!(delayless.validate_host().is_err());
    let good = load(serde_json::json!({"qemu_terminate": {"mode": "ignore", "times": 1}})).unwrap();
    good.validate_host().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_system_hosts_configuration_must_be_roots_and_unwritable_by_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.json");
    assert_eq!(trusted_system_config(&path).unwrap(), None);
    fs::write(&path, b"{}").unwrap();
    // The tests run as an ordinary user, so the file is not root's.
    if sys::user_id() == 0 {
        assert_eq!(trusted_system_config(&path).unwrap(), Some(path.clone()));
        crate::test_support::set_mode(&path, 0o666);
    }
    let error = trusted_system_config(&path).unwrap_err();
    assert!(error.to_string().contains("owned by root"), "{error}");
}
