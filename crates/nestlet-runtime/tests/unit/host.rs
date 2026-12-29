use super::*;
use crate::test_support::{set_mode, symlink};
use serde_json::json;

struct Assets {
    dir: tempfile::TempDir,
}

impl Assets {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["kernel", "initramfs", "boot.qcow2", "blank.qcow2"] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        fs::create_dir(dir.path().join("cache")).unwrap();
        // A Windows host takes it from beside its own program, which is this test.
        #[cfg(windows)]
        let _ = fs::File::create_new(crate::install::beside("nestlet-net").unwrap());
        for tool in ["qemu", "qemu-img", "mkfs"] {
            let path = dir.path().join(tool);
            fs::write(&path, b"#!/bin/sh\n").unwrap();
            set_mode(&path, 0o755);
        }
        Self { dir }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn assets(&self) -> HostAssets {
        HostAssets {
            mkfs_ext4: Some(self.path("mkfs")),
            ..HostAssets::new(
                self.path("kernel"),
                self.path("initramfs"),
                self.path("boot.qcow2"),
                self.path("blank.qcow2"),
                self.path("cache"),
                BackendConfig::Qemu {
                    qemu: Some(self.path("qemu")),
                    qemu_img: Some(self.path("qemu-img")),
                },
            )
        }
    }
}

#[test]
fn valid_assets_build_a_host_without_creating_anything() {
    let fixture = Assets::new();
    let before = fs::read_dir(fixture.dir.path()).unwrap().count();
    Host::new(fixture.assets()).unwrap();
    assert_eq!(fs::read_dir(fixture.dir.path()).unwrap().count(), before);
    assert_eq!(fs::read_dir(fixture.path("cache")).unwrap().count(), 0);
}

#[test]
fn a_missing_or_wrong_kind_item_is_named() {
    for (item, mutate) in [
        ("kernel", &|a: &mut HostAssets| {
            a.kernel = a.kernel.with_file_name("gone")
        }),
        ("initramfs", &|a: &mut HostAssets| {
            a.initramfs = a.cache_dir.clone()
        }),
        ("boot image", &|a: &mut HostAssets| {
            a.boot_image = a.cache_dir.clone()
        }),
        ("blank disk", &|a: &mut HostAssets| {
            a.blank_disk = a.blank_disk.with_file_name("gone")
        }),
        ("firmware", &|a: &mut HostAssets| {
            a.firmware = Some(a.kernel.with_file_name("gone"))
        }),
        ("cache directory", &|a: &mut HostAssets| {
            a.cache_dir = a.kernel.clone()
        }),
        ("qemu-img", &|a: &mut HostAssets| {
            let BackendConfig::Qemu { qemu_img, .. } = &mut a.backend else {
                unreachable!("the fixture selects QEMU")
            };
            // Any file can be a program on Windows.
            *qemu_img = Some(if cfg!(windows) {
                a.cache_dir.clone()
            } else {
                a.kernel.clone()
            })
        }),
    ] as [(&str, &dyn Fn(&mut HostAssets)); 7]
    {
        let fixture = Assets::new();
        let mut assets = fixture.assets();
        mutate(&mut assets);
        let error = Host::new(assets).unwrap_err();
        assert!(error.to_string().starts_with(item), "{item}: {error}");
    }
}

#[test]
fn tools_resolve_from_path_first_then_the_sbin_directories() {
    let fixture = Assets::new();
    let sbin = fixture.dir.path().to_str().unwrap();
    let empty = std::ffi::OsString::from("/nonexistent");
    // Not on PATH but in an sbin directory: found there (Debian's user PATH omits sbin).
    assert_eq!(
        find_executable("mkfs", Some(&empty), &[sbin]),
        Some(fixture.path("mkfs"))
    );
    assert_eq!(find_executable("mkfs", Some(&empty), &[]), None);
    // A hit on PATH wins over the sbin directories.
    let other = tempfile::tempdir().unwrap();
    let first = other.path().join("mkfs");
    fs::write(&first, b"#!/bin/sh\n").unwrap();
    set_mode(&first, 0o755);
    assert_eq!(
        find_executable("mkfs", Some(other.path().as_os_str()), &[sbin]),
        Some(first)
    );
}

#[test]
fn an_unresolvable_tool_is_named_and_a_symlink_to_a_file_is_accepted() {
    let fixture = Assets::new();
    let mut assets = fixture.assets();
    let error = tool("nestlet-no-such-tool-xyz", None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(error.to_string().starts_with("nestlet-no-such-tool-xyz"));
    let link = fixture.path("qemu-link");
    symlink(fixture.path("qemu"), &link).unwrap();
    assets.mkfs_ext4 = Some(link);
    Host::new(assets).unwrap();
}

#[test]
fn requests_use_the_documented_defaults() {
    let fixture = Assets::new();
    let host = Host::new(fixture.assets()).unwrap();
    let layout = Path::new("/layout");
    let request = host.request(layout);
    assert_eq!(request.layout, layout);
    assert_eq!(request.output_base, fixture.path("blank.qcow2"));
    assert_eq!(request.destination, fixture.path("cache"));
    assert_eq!(request.mkfs_ext4, fixture.path("mkfs"));
    assert_eq!(request.input_limits.bytes, InputLimits::default().bytes);
    assert_eq!(
        request.oci_limits.config_bytes,
        OciLimits::default().config_bytes
    );
    assert_eq!(
        request.materialize_limits.path_bytes,
        MaterializeLimits::default().path_bytes
    );
    assert_eq!(request.execution_timeout, Duration::from_secs(600));
    let config = host.workspace_config();
    assert_eq!(config.platform, Platform::LINUX_X86_64);
    assert_eq!(config.kernel, fixture.path("kernel"));
    assert_eq!(config.base_image, fixture.path("boot.qcow2"));
    assert!(config.network.is_none() && config.proxy.is_none());
    assert_eq!(config.startup_timeout, Duration::from_secs(60));
    assert_eq!(config.shutdown_timeout, Duration::from_secs(10));
}

#[cfg(unix)]
fn vz(helper: PathBuf) -> BackendConfig {
    BackendConfig::Vz {
        helper: Some(helper),
        guest: VzGuest::Linux,
    }
}

#[cfg(unix)]
fn vz_macos(helper: PathBuf, bundle: PathBuf) -> BackendConfig {
    BackendConfig::Vz {
        helper: Some(helper),
        guest: VzGuest::MacOs { bundle },
    }
}

#[cfg(unix)]
#[test]
fn vz_is_selected_only_on_macos_aarch64_with_an_absolute_executable_helper() {
    let fixture = Assets::new();
    // `qemu` in the fixture is an executable file; `kernel` is not executable.
    let helper = fixture.path("qemu");
    let backend = resolve_backend(vz(helper.clone()), "macos", "aarch64").unwrap();
    assert_eq!(backend.name(), "vz");
    assert_eq!(
        guest_platform(backend.as_ref()).unwrap(),
        Platform::LINUX_AARCH64
    );

    for (os, arch) in [
        ("linux", "x86_64"),
        ("linux", "aarch64"),
        ("macos", "x86_64"),
    ] {
        let error = resolve_backend(vz(helper.clone()), os, arch).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("macOS aarch64"), "{error}");
        assert!(error.to_string().contains(arch), "{error}");
    }

    for (helper, kind, text) in [
        (
            PathBuf::from("helper"),
            io::ErrorKind::InvalidInput,
            "absolute",
        ),
        (fixture.path("gone"), io::ErrorKind::NotFound, "vz helper"),
        (
            fixture.path("kernel"),
            io::ErrorKind::InvalidInput,
            "executable",
        ),
        (
            fixture.path("cache"),
            io::ErrorKind::InvalidInput,
            "executable",
        ),
    ] {
        let error = resolve_backend(vz(helper.clone()), "macos", "aarch64").unwrap_err();
        assert_eq!(error.kind(), kind, "{}: {error}", helper.display());
        assert!(error.to_string().contains(text), "{error}");
        assert!(
            error.to_string().contains(&*helper.to_string_lossy()),
            "{error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn the_vz_macos_guest_needs_an_absolute_bundle_directory() {
    let fixture = Assets::new();
    let helper = fixture.path("qemu");
    let backend = resolve_backend(
        vz_macos(helper.clone(), fixture.path("cache")),
        "macos",
        "aarch64",
    )
    .unwrap();
    assert_eq!(backend.name(), "vz");
    assert_eq!(
        guest_platform(backend.as_ref()).unwrap(),
        Platform::MACOS_AARCH64
    );
    let error = resolve_backend(
        vz_macos(helper.clone(), fixture.path("cache")),
        "linux",
        "x86_64",
    )
    .unwrap_err();
    assert!(error.to_string().contains("macOS aarch64"), "{error}");

    for (bundle, kind, text) in [
        (
            PathBuf::from("bundle"),
            io::ErrorKind::InvalidInput,
            "absolute",
        ),
        (
            fixture.path("gone"),
            io::ErrorKind::NotFound,
            "vz macOS bundle",
        ),
        (
            fixture.path("kernel"),
            io::ErrorKind::InvalidInput,
            "a directory",
        ),
    ] {
        let error = resolve_backend(vz_macos(helper.clone(), bundle.clone()), "macos", "aarch64")
            .unwrap_err();
        assert_eq!(error.kind(), kind, "{}: {error}", bundle.display());
        assert!(error.to_string().contains(text), "{error}");
        assert!(
            error.to_string().contains(&*bundle.to_string_lossy()),
            "{error}"
        );
    }
}

#[cfg(all(unix, not(all(target_os = "macos", target_arch = "aarch64"))))]
#[test]
fn a_host_that_is_not_macos_aarch64_refuses_vz() {
    let fixture = Assets::new();
    let mut assets = fixture.assets();
    assets.backend = vz(fixture.path("qemu"));
    let error = Host::new(assets).unwrap_err();
    assert!(error.to_string().contains("macOS aarch64"), "{error}");
}

#[cfg(unix)]
#[test]
fn the_guest_platform_is_the_one_the_backend_declares() {
    let mut backend = crate::lifecycle_tests::AlternateBackend::new(
        QemuBackend::new("/bin/true".into(), "/bin/true".into()),
        false,
    );
    assert_eq!(guest_platform(&backend).unwrap(), Platform::LINUX_AARCH64);

    for platforms in [
        &[][..],
        &[Platform::LINUX_X86_64, Platform::LINUX_AARCH64][..],
    ] {
        backend.platforms = platforms;
        let error = guest_platform(&backend).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("alternate"));
        assert!(error.to_string().contains("exactly one"));
    }
}

fn image(config: serde_json::Value) -> PreparedImage {
    PreparedImage {
        disk: PathBuf::from("/cache/disk.qcow2"),
        image: VerifiedOci {
            manifest_digest: "sha256:m".into(),
            config,
            layer_count: 1,
        },
    }
}

#[test]
fn default_argv_is_entrypoint_then_cmd() {
    let argv = |config| image(json!({ "config": config })).default_argv();
    let strings = |items: &[&str]| Some(items.iter().map(|s| s.to_string()).collect());
    assert_eq!(
        argv(json!({"Entrypoint": ["/bin/app", "--serve"], "Cmd": ["--port", "80"]})),
        strings(&["/bin/app", "--serve", "--port", "80"])
    );
    assert_eq!(
        argv(json!({"Cmd": ["sh", "-c", "true"]})),
        strings(&["sh", "-c", "true"])
    );
    assert_eq!(
        argv(json!({"Entrypoint": ["/app"], "Cmd": null})),
        strings(&["/app"])
    );
    for none in [
        json!({}),
        json!({"Entrypoint": [], "Cmd": []}),
        json!({"Entrypoint": null}),
    ] {
        assert_eq!(argv(none), None);
    }
    assert_eq!(image(json!({})).default_argv(), None);
}

#[test]
fn malformed_commands_are_not_guessed() {
    let argv = |config| image(json!({ "config": config })).default_argv();
    for bad in [
        json!({"Entrypoint": "/bin/app"}),
        json!({"Entrypoint": ["/bin/app", 7]}),
        json!({"Entrypoint": ["/bin/app"], "Cmd": {"a": 1}}),
    ] {
        assert_eq!(argv(bad), None);
    }
}

#[test]
fn accessors_expose_the_verified_metadata() {
    let prepared = image(json!({"config": {}}));
    assert_eq!(prepared.disk(), Path::new("/cache/disk.qcow2"));
    assert_eq!(prepared.manifest_digest(), "sha256:m");
    assert_eq!(prepared.config(), &json!({"config": {}}));
}

#[cfg(unix)]
#[test]
fn a_macos_host_refuses_oci_preparation_before_creating_anything() {
    let fixture = Assets::new();
    let backend = std::sync::Arc::new(crate::macos_lifecycle_tests::FakeMac::new(
        Some(fixture.path("cache")),
        crate::macos_lifecycle_tests::Launch::Ready,
    ));
    let host = Host {
        run_root: fixture.path("run"),
        platform: Platform::MACOS_AARCH64,
        backend: backend.clone(),
        mkfs_ext4: fixture.path("mkfs"),
        kernel: fixture.path("kernel"),
        initramfs: fixture.path("initramfs"),
        firmware: None,
        boot_image: fixture.path("boot.qcow2"),
        blank_disk: fixture.path("blank.qcow2"),
        cache_dir: fixture.path("cache"),
    };
    let error = host.prepare(&fixture.path("layout")).unwrap_err();
    assert!(
        error
            .cause
            .contains("does not support OCI images for macos/aarch64 guests"),
        "{}",
        error.cause
    );
    assert!(error.start.is_none() && error.workspace.is_none());
    assert!(backend.launched.lock().unwrap().is_empty());
    assert_eq!(fs::read_dir(fixture.path("cache")).unwrap().count(), 0);
}
