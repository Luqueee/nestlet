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
    assert!(matches!(
        defaults.backend,
        Backend::Qemu {
            qemu: None,
            qemu_img: None
        }
    ));
    assert_eq!(defaults.max_machines, 4);
    assert_eq!(defaults.lease_ms, 3000);
    assert!(defaults.store.is_none() && defaults.registries.is_none() && defaults.nat);
    defaults.validate_host().unwrap();
    assert!(!Config::parse(br#"{"nat": false}"#).unwrap().nat);
    assert!(defaults.passt.is_none());
    let base = serde_json::json!({
        "socket": "/tmp/host.sock",
        "store": "/store",
        "firmware": { "code": "/code.fd", "vars_template": "/vars.fd" },
        "bridges": ["br0"],
        "max_machines": 4
    });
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
fn the_vz_backend_takes_one_required_helper_and_nothing_else() {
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
    let host = |backend| {
        host_assets(
            install::GuestAssets {
                kernel: "/kernel".into(),
                initramfs: "/initramfs".into(),
                boot_image: "/boot".into(),
                blank_disk: "/blank".into(),
            },
            "/cache".into(),
            backend,
            None,
        )
    };
    let error = host(Backend::Vz {
        helper: "relative".into(),
        guest: Guest::Linux,
        bundle: None,
    })
    .unwrap_err();
    assert!(error.to_string().contains("absolute"), "{error}");
    let error = host(Backend::Vz {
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
    let host = Admission::User(1000);
    assert!(peer_allowed(Some(1000), host));
    assert!(!peer_allowed(Some(1001), host));
    assert!(!peer_allowed(Some(0), host), "root is not special");
    assert!(
        !peer_allowed(None, host),
        "unreadable credentials are refused"
    );
    assert!(peer_allowed(Some(0), Admission::User(0)));
}

#[test]
fn a_system_host_serves_every_user_it_can_identify() {
    assert!(peer_allowed(Some(0), Admission::Anyone));
    assert!(peer_allowed(Some(1000), Admission::Anyone));
    assert!(!peer_allowed(None, Admission::Anyone));
}

#[tokio::test]
async fn a_peer_of_another_user_is_closed_before_a_request() {
    use tokio::io::AsyncReadExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let own = rustix::process::geteuid().as_raw();

    // The host's own user: the connection reaches the server.
    let mut served = std::pin::pin!(admit(
        UnixListenerStream::new(listener),
        Admission::User(own)
    ));
    let mut client = UnixStream::connect(&path).await.unwrap();
    assert!(served.next().await.unwrap().is_ok());
    drop(client);

    // Another user (the host believes it runs as someone else): the stream drops the connection,
    // the client sees the end of the stream, and nothing is yielded to the server.
    let listener = UnixListener::bind(dir.path().join("other.sock")).unwrap();
    let mut served = std::pin::pin!(admit(
        UnixListenerStream::new(listener),
        Admission::User(own + 1)
    ));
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

fn env_value(value: &str) -> Option<std::ffi::OsString> {
    Some(value.into())
}

#[test]
fn a_foreground_bind_over_a_held_socket_says_who_may_hold_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let _held = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let error = bind(&path).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
    assert!(error.to_string().contains("systemd holds it"), "{error}");
}

#[test]
fn an_inherited_socket_is_adopted_only_for_this_process_and_one_descriptor() {
    use std::os::fd::{AsRawFd, IntoRawFd};
    let dir = tempfile::tempdir().unwrap();
    let pid = std::process::id();
    let bound = |name: &str| std::os::unix::net::UnixListener::bind(dir.path().join(name)).unwrap();

    // No variables: nothing is meant for this process.
    assert!(adopt_listener(None, None, pid, 3).unwrap().is_none());
    // Another process's socket is neither adopted nor an error; the descriptor stays untouched.
    let other = bound("other.sock");
    let fd = other.as_raw_fd();
    assert!(
        adopt_listener(env_value(&(pid + 1).to_string()), env_value("1"), pid, fd)
            .unwrap()
            .is_none()
    );
    assert!(
        adopt_listener(env_value("junk"), env_value("1"), pid, fd)
            .unwrap()
            .is_none()
    );
    // No descriptors, or more than one, for this process.
    assert!(
        adopt_listener(env_value(&pid.to_string()), env_value("0"), pid, fd)
            .unwrap()
            .is_none()
    );
    for fds in ["2", "x", ""] {
        let error =
            adopt_listener(env_value(&pid.to_string()), env_value(fds), pid, fd).unwrap_err();
        assert!(error.to_string().contains("LISTEN_FDS"), "{error}");
    }

    // Not a listening Unix stream socket: a file, a datagram socket, a connected stream.
    let file = fs::File::open(dir.path()).unwrap();
    let datagram = std::os::unix::net::UnixDatagram::bind(dir.path().join("d.sock")).unwrap();
    let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    for fd in [
        file.as_raw_fd(),
        datagram.as_raw_fd(),
        stream.as_raw_fd(),
        999,
    ] {
        let error =
            adopt_listener(env_value(&pid.to_string()), env_value("1"), pid, fd).unwrap_err();
        assert!(
            error.to_string().contains("listening Unix stream socket"),
            "{error}"
        );
    }

    // A listening socket is adopted, close-on-exec and non-blocking.
    let listener = adopt_listener(
        env_value(&pid.to_string()),
        env_value("1"),
        pid,
        other.into_raw_fd(),
    )
    .unwrap()
    .expect("adopted");
    // SAFETY: plain flag read on a descriptor the listener owns.
    assert_ne!(
        unsafe { libc::fcntl(listener.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
        0
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

fn system_config_with_faults(faults: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "socket": "/tmp/host.sock",
        "backend": { "kind": "qemu" },
        "store": "/store",
        "firmware": { "code": "/code", "vars_template": "/vars" },
        "faults": faults,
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

#[tokio::test]
async fn a_system_socket_is_open_to_everyone_in_a_directory_only_its_owner_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    // The directory must be exactly the mode a system host promises, not the private one.
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        bind_with(&path, 0o755, 0o666).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let _listener = bind_with(&path, 0o755, 0o666).unwrap();
    assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o7777, 0o666);
}

#[test]
fn a_system_hosts_configuration_must_be_roots_and_unwritable_by_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.json");
    assert_eq!(trusted_system_config(&path).unwrap(), None);
    fs::write(&path, b"{}").unwrap();
    // The tests run as an ordinary user, so the file is not root's.
    if rustix::process::geteuid().is_root() {
        assert_eq!(trusted_system_config(&path).unwrap(), Some(path.clone()));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    }
    let error = trusted_system_config(&path).unwrap_err();
    assert!(error.to_string().contains("owned by root"), "{error}");
}
