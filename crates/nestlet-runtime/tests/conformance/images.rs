use crate::common::finish_network_test;
use crate::harness::{Harness, executable, sha256};
use nestlet_images::{InputLimits, MaterializeLimits, OciLimits};
use nestlet_runtime::{
    ExitStatus, GuestOciPreparation, Host, HostAssets, LogMode, NetworkConfig, ProcessOutcome,
    RunOptions, TcpForward, Workspace, WorkspaceConfig, WorkspaceProcessRequest,
    prepare_cached_guest_oci, prepare_guest_oci,
};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddrV4, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
/// The OCI fixture for the guest under test, in a new directory under `dir`.
///
/// It is built by `fixtures/oci/build.sh` for x86-64 Linux. Set `NESTLET_OCI_FIXTURE` to a
/// directory holding a prebuilt fixture (`layout/` inside it, for example the arm64 one
/// cross-built with `NESTLET_OCI_ARCH=arm64`) to use that instead, as a macOS host must.
fn oci_fixture(dir: &Path) -> PathBuf {
    let root = dir.join("fixture");
    let output = match env::var_os("NESTLET_OCI_FIXTURE") {
        Some(prebuilt) => Command::new(executable("cp"))
            .arg("-R")
            .arg(prebuilt)
            .arg(&root)
            .output()
            .unwrap(),
        None => {
            let build = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oci/build.sh");
            Command::new(executable("bash"))
                .arg(build)
                .arg(&root)
                .output()
                .unwrap()
        }
    };
    assert!(
        output.status.success(),
        "OCI fixture: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    root
}

pub(crate) fn guest_oci_preparation(harness: &Harness) {
    let fixture = harness.control_fixture();
    let helper =
        PathBuf::from(env::var_os("NESTLET_OCI_HELPER").expect("static guest helper required"));
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let run = |program: &str, args: &[&std::ffi::OsStr]| {
        let output = Command::new(executable(program))
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{program}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let layout_root = oci_fixture(dir);
    let layout = layout_root.join("layout");
    // Make the verified config larger than the agent's former fixed 4 MiB cap.
    let mut index: serde_json::Value =
        serde_json::from_slice(&fs::read(layout.join("index.json")).unwrap()).unwrap();
    let blobs = layout.join("blobs/sha256");
    let manifest_id = index["manifests"][0]["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(blobs.join(manifest_id)).unwrap()).unwrap();
    let config_id = manifest["config"]["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let mut image: serde_json::Value =
        serde_json::from_slice(&fs::read(blobs.join(config_id)).unwrap()).unwrap();
    image["config"]["Labels"] = serde_json::json!({"padding": "x".repeat(4 * 1024 * 1024)});
    let store_blob = |value: &serde_json::Value| {
        use sha2::{Digest, Sha256};
        let bytes = serde_json::to_vec(value).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        fs::write(blobs.join(&digest), &bytes).unwrap();
        (format!("sha256:{digest}"), bytes.len())
    };
    let (digest, size) = store_blob(&image);
    manifest["config"]["digest"] = digest.into();
    manifest["config"]["size"] = size.into();
    let (digest, size) = store_blob(&manifest);
    index["manifests"][0]["digest"] = digest.into();
    index["manifests"][0]["size"] = size.into();
    fs::write(
        layout.join("index.json"),
        serde_json::to_vec(&index).unwrap(),
    )
    .unwrap();
    fs::copy(&helper, dir.join("nestlet-oci-prepare")).unwrap();
    let initramfs = dir.join("initramfs.cpio.gz");
    fs::copy(fixture.join("initramfs.cpio.gz"), &initramfs).unwrap();
    let output = Command::new(executable("bash"))
        .args(["-c", "set -euo pipefail; printf 'nestlet-oci-prepare\\n' | cpio -o -H newc 2>/dev/null | gzip -n >> \"$1\"", "bash"])
        .arg(&initramfs).current_dir(dir).output().unwrap();
    assert!(
        output.status.success(),
        "append helper: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let raw = dir.join("base.raw");
    fs::File::create(&raw)
        .unwrap()
        .set_len(128 * 1024 * 1024)
        .unwrap();
    run(
        "mkfs.ext4",
        &["-q".as_ref(), "-F".as_ref(), raw.as_os_str()],
    );
    let base = dir.join("base.qcow2");
    harness.disk_from_raw(&raw, &base);
    let config = || WorkspaceConfig {
        filesystems: Vec::new(),
        run_root: None,
        initramfs: initramfs.clone(),
        ..harness.workspace(&fixture)
    };
    let exported = dir.join("exported.qcow2");
    let mkfs_ext4 = executable("mkfs.ext4");
    let prepare =
        |destination: &Path, oci_limits: OciLimits, materialize_limits: MaterializeLimits| {
            prepare_guest_oci(
                config(),
                GuestOciPreparation {
                    layout: &layout,
                    output_base: &base,
                    destination,
                    mkfs_ext4: &mkfs_ext4,
                    input_limits: InputLimits {
                        bytes: 32 * 1024 * 1024,
                        blobs: 32,
                    },
                    oci_limits,
                    materialize_limits,
                    execution_timeout: Duration::from_secs(60),
                },
            )
        };
    let oversized = dir.join("oversized-config.qcow2");
    let error = prepare(
        &oversized,
        OciLimits {
            config_bytes: 4 * 1024 * 1024,
            ..OciLimits::default()
        },
        MaterializeLimits::default(),
    )
    .expect_err("configured config limit must reject oversized image");
    assert!(error.cause.contains("limit"), "{error}");
    assert!(!oversized.exists());
    prepare(
        &exported,
        OciLimits::default(),
        MaterializeLimits::default(),
    )
    .expect("materialize OCI in guest");
    let exported_raw = dir.join("exported.raw");
    harness.disk_to_raw(&exported, &exported_raw);
    let inspect = |command: &str| {
        Command::new(executable("debugfs"))
            .args(["-R", command])
            .arg(&exported_raw)
            .output()
            .unwrap()
    };
    assert_eq!(
        inspect("cat /rootfs/preserved.txt").stdout,
        b"preserved lower file\n"
    );
    let listing = String::from_utf8(inspect("ls -p /rootfs").stdout).unwrap();
    assert!(!listing.contains("/removed.txt/"), "{listing}");
    assert!(!listing.contains("/oci-entrypoint-ran/"), "{listing}");
    assert!(listing.contains("/workload/"), "{listing}");

    let index: serde_json::Value =
        serde_json::from_slice(&fs::read(layout.join("index.json")).unwrap()).unwrap();
    let manifest_digest = index["manifests"][0]["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(layout.join("blobs/sha256").join(manifest_digest)).unwrap(),
    )
    .unwrap();
    let config_digest = manifest["config"]["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let expected_config: serde_json::Value =
        serde_json::from_slice(&fs::read(layout.join("blobs/sha256").join(config_digest)).unwrap())
            .unwrap();
    let metadata: serde_json::Value =
        serde_json::from_slice(&inspect("cat /nestlet-oci-metadata.json").stdout).unwrap();
    assert_eq!(metadata["version"], 1);
    assert_eq!(metadata["manifest_digest"], index["manifests"][0]["digest"]);
    assert_eq!(metadata["config"], expected_config);
    assert!(inspect("cat /nestlet-oci-metadata.json").stdout.len() > 4 * 1024 * 1024);
    let metadata_size =
        String::from_utf8(inspect("cat /nestlet-oci-metadata.size").stdout).unwrap();
    assert_eq!(
        metadata_size.parse::<usize>().unwrap(),
        serde_json::to_vec(&metadata).unwrap().len()
    );

    let mut image_workspace = Workspace::start_with_workspace_disk(config(), &exported).unwrap();
    let image_directory = image_workspace.directory().to_owned();
    let image_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        image_workspace
            .enable_control(Duration::from_secs(10))
            .unwrap();
        let stdout = Arc::new(Mutex::new(Vec::new()));
        let captured = stdout.clone();
        let workload = image_workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec!["/workload".into(), "explicit".into()],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Callbacks {
                    stdout: Box::new(move |bytes| {
                        captured.lock().unwrap().extend_from_slice(bytes);
                        Ok(())
                    }),
                    stderr: Box::new(|_| Ok(())),
                },
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(workload.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
        assert_eq!(&*stdout.lock().unwrap(), b"oci fixture workload explicit\n");
    }));
    finish_network_test(
        image_result,
        &mut [&mut image_workspace],
        &[image_directory],
    );

    run(
        "debugfs",
        &[
            "-w".as_ref(),
            "-R".as_ref(),
            "mkdir /nestlet-oci-metadata.json".as_ref(),
            raw.as_os_str(),
        ],
    );
    let conflicting_base = dir.join("conflicting-base.qcow2");
    harness.disk_from_raw(&raw, &conflicting_base);
    let conflict_output = dir.join("metadata-failure.qcow2");
    let error = prepare_guest_oci(
        config(),
        GuestOciPreparation {
            layout: &layout,
            output_base: &conflicting_base,
            destination: &conflict_output,
            mkfs_ext4: &mkfs_ext4,
            input_limits: InputLimits {
                bytes: 32 * 1024 * 1024,
                blobs: 32,
            },
            oci_limits: OciLimits::default(),
            materialize_limits: MaterializeLimits::default(),
            execution_timeout: Duration::from_secs(60),
        },
    )
    .expect_err("metadata collision must fail preparation");
    assert!(
        error.cause.contains("save verified OCI metadata"),
        "{error}"
    );
    assert!(
        !conflict_output.exists(),
        "metadata failure published an image"
    );

    let limited = dir.join("limited.qcow2");
    let error = prepare(
        &limited,
        OciLimits::default(),
        MaterializeLimits {
            file_bytes: 1,
            ..MaterializeLimits::default()
        },
    )
    .expect_err("guest must enforce configured file limit");
    assert!(error.cause.contains("limit"), "{error}");
    assert!(!limited.exists(), "limited input published an image");

    let limited_index = dir.join("limited-index.qcow2");
    let error = prepare(
        &limited_index,
        OciLimits {
            index_bytes: 1,
            ..OciLimits::default()
        },
        MaterializeLimits::default(),
    )
    .expect_err("guest must enforce configured OCI metadata limit");
    assert!(error.cause.contains("limit"), "{error}");
    assert!(
        !limited_index.exists(),
        "limited metadata published an image"
    );

    let layout_hashes = || {
        let mut paths = vec![layout.join("oci-layout"), layout.join("index.json")];
        paths.extend(
            fs::read_dir(layout.join("blobs/sha256"))
                .unwrap()
                .map(|entry| entry.unwrap().path()),
        );
        paths.sort();
        paths
            .into_iter()
            .map(|path| {
                let hash = sha256(&path);
                (path, hash)
            })
            .collect::<Vec<_>>()
    };
    let original_layout = layout_hashes();
    let original_base = sha256(&base);
    let original_boot = sha256(&harness.base_image(&fixture));
    let cache = dir.join("cache");
    fs::create_dir(&cache).unwrap();
    let cached = |config: WorkspaceConfig, mkfs: &Path, limits: MaterializeLimits| {
        prepare_cached_guest_oci(
            config,
            GuestOciPreparation {
                layout: &layout,
                output_base: &base,
                destination: &cache,
                mkfs_ext4: mkfs,
                input_limits: InputLimits {
                    bytes: 32 * 1024 * 1024,
                    blobs: 32,
                },
                oci_limits: OciLimits::default(),
                materialize_limits: limits,
                execution_timeout: Duration::from_secs(60),
            },
        )
    };
    let cached_base =
        cached(config(), &mkfs_ext4, MaterializeLimits::default()).expect("prepare shared cache");
    let cached_hash = sha256(&cached_base);
    let no_mkfs = dir.join("missing-mkfs");
    let no_vm = || {
        let mut unavailable = config();
        unavailable.backend = harness.unavailable_backend();
        unavailable
    };
    assert_eq!(
        cached(no_vm(), &no_mkfs, MaterializeLimits::default())
            .expect("cache hit without preparation tools"),
        cached_base
    );
    let error = cached(
        config(),
        &mkfs_ext4,
        MaterializeLimits {
            file_bytes: 1,
            ..MaterializeLimits::default()
        },
    )
    .expect_err("stricter extraction limit must not reuse cached result");
    assert!(error.cause.contains("limit"), "{error}");

    // A different preparation guest must not reuse a disk built by this one. With
    // the VM unavailable, a miss fails to start instead of returning the cache.
    let changed_guest = dir.join("changed-initramfs.gz");
    let mut bytes = fs::read(&initramfs).unwrap();
    bytes.push(0);
    fs::write(&changed_guest, bytes).unwrap();
    let mut other_guest = no_vm();
    other_guest.initramfs = changed_guest;
    cached(other_guest, &no_mkfs, MaterializeLimits::default())
        .expect_err("a changed guest must not hit the cache");
    let entries: Vec<_> = fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(entries, [cached_base.parent().unwrap().to_path_buf()]);

    let reserve = || {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().to_string().parse().unwrap()
    };
    let endpoints: [SocketAddrV4; 2] = [reserve(), reserve()];
    let forwarded = |endpoint: SocketAddrV4| {
        let mut forwarded = config();
        forwarded.network = Some(NetworkConfig {
            forwards: vec![TcpForward {
                host: endpoint,
                guest: SocketAddrV4::new(harness.guest_ipv4(), 8080),
            }],
            // The guest talks to lab services on the host's 127.0.0.1 through 10.0.2.2.
            host_loopback: true,
            ..Default::default()
        });
        forwarded
    };
    let mut first = Workspace::start_with_workspace_disk(forwarded(endpoints[0]), &cached_base)
        .expect("start first cached workspace");
    let mut second = match Workspace::start_with_workspace_disk(
        forwarded(endpoints[1]),
        &cached_base,
    ) {
        Ok(workspace) => workspace,
        Err(mut error) => {
            let first_cleanup = first.stop();
            let second_cleanup = error.pending.as_mut().map(|workspace| workspace.stop());
            let preparation_cleanup = error
                .preparation
                .as_mut()
                .map(|preparation| preparation.retry_cleanup());
            panic!(
                "start second cached workspace: {error}; first cleanup: {first_cleanup:?}; second cleanup: {second_cleanup:?}; preparation cleanup: {preparation_cleanup:?}"
            );
        }
    };
    let directories = [first.directory().to_owned(), second.directory().to_owned()];
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for workspace in [&mut first, &mut second] {
            workspace.enable_control(Duration::from_secs(10)).unwrap();
        }
        let probe = |workspace: &Workspace, mode: &str| {
            let process = workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/workload".into(), mode.into()],
                        cwd: None,
                        env: vec![],
                        user: None,
                        use_proxy: false,
                    },
                    LogMode::Inherit,
                    Duration::from_secs(10),
                )
                .expect("start cached workspace probe");
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = sender.send(process.wait());
            });
            assert_eq!(
                receiver
                    .recv_timeout(Duration::from_secs(20))
                    .expect("cached workspace probe timed out"),
                ProcessOutcome::Exited(ExitStatus::Code(0)),
                "cached workspace probe {mode} failed"
            );
        };
        probe(&first, "write-private");
        // Creating and starting workspaces never runs the image ENTRYPOINT or CMD.
        probe(&first, "check-no-entrypoint");
        probe(&second, "check-no-entrypoint");
        probe(&second, "check-original");

        // Run `/workload` with explicit context and capture its streamed stdout.
        let start = |workspace: &Workspace,
                     mode: &[&str],
                     cwd: Option<&str>,
                     env: &[(&str, &str)],
                     user: Option<&str>| {
            let stdout = Arc::new(Mutex::new(Vec::new()));
            let captured = stdout.clone();
            let process = workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: std::iter::once("/workload")
                            .chain(mode.iter().copied())
                            .map(String::from)
                            .collect(),
                        cwd: cwd.map(String::from),
                        env: env
                            .iter()
                            .map(|(key, value)| (key.to_string(), value.to_string()))
                            .collect(),
                        user: user.map(String::from),
                        use_proxy: false,
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            captured.lock().unwrap().extend_from_slice(bytes);
                            Ok(())
                        }),
                        stderr: Box::new(|_| Ok(())),
                    },
                    Duration::from_secs(10),
                )
                .expect("start cached workspace workload");
            (process, stdout)
        };
        let finish = |(process, stdout): (nestlet_runtime::Process, Arc<Mutex<Vec<u8>>>)| {
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = sender.send(process.wait());
            });
            let outcome = receiver
                .recv_timeout(Duration::from_secs(20))
                .expect("cached workspace workload timed out");
            let output = String::from_utf8(stdout.lock().unwrap().clone()).unwrap();
            (outcome, output)
        };
        // Image Env, WorkingDir and User are defaults; request values override them.
        assert_eq!(
            finish(start(&first, &["context"], None, &[], None)),
            (
                ProcessOutcome::Exited(ExitStatus::Code(0)),
                "cwd=/ uid=0 gid=0 FIXTURE=oci EXTRA=\n".to_owned()
            )
        );
        assert_eq!(
            finish(start(
                &second,
                &["context"],
                Some("/dev"),
                &[("FIXTURE", "override"), ("EXTRA", "yes")],
                Some("1:1"),
            )),
            (
                ProcessOutcome::Exited(ExitStatus::Code(0)),
                "cwd=/dev uid=1 gid=1 FIXTURE=override EXTRA=yes\n".to_owned()
            )
        );
        // A listener in one instance reaches the host through its forward, while
        // the other instance reaches a host listener through the guest gateway.
        let (server, server_output) = start(&first, &["serve"], None, &[], None);
        let ready = Instant::now();
        while !server_output.lock().unwrap().starts_with(b"ready\n") {
            assert!(ready.elapsed() < Duration::from_secs(10), "serve not ready");
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut connection =
            TcpStream::connect_timeout(&endpoints[0].into(), Duration::from_secs(5)).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reply = String::new();
        connection.read_to_string(&mut reply).unwrap();
        assert_eq!(reply, "guest-ok FIXTURE=oci\n");
        assert!(server.stop(Duration::from_secs(5)).unwrap());
        assert_eq!(
            server.wait(),
            ProcessOutcome::Exited(ExitStatus::Signal(15))
        );
        let outbound = TcpListener::bind("127.0.0.1:0").unwrap();
        let outbound_port = outbound.local_addr().unwrap().port().to_string();
        let host = std::thread::spawn(move || {
            let (mut stream, _) = outbound.accept().unwrap();
            stream.write_all(b"host-ok\n").unwrap();
        });
        assert_eq!(
            finish(start(&second, &["fetch", &outbound_port], None, &[], None)),
            (
                ProcessOutcome::Exited(ExitStatus::Code(0)),
                "host-ok\n".to_owned()
            )
        );
        host.join().unwrap();

        first.stop().expect("stop first cached workspace");
        assert!(!directories[0].exists());
        probe(&second, "check-original");
        assert_eq!(
            cached(no_vm(), &no_mkfs, MaterializeLimits::default())
                .expect("reuse cache while second workspace runs"),
            cached_base
        );
    }));
    finish_network_test(result, &mut [&mut first, &mut second], &directories);
    for endpoint in endpoints {
        assert!(
            TcpListener::bind(endpoint).is_ok(),
            "forwarded listener {endpoint} was not released"
        );
    }
    assert_eq!(
        cached(no_vm(), &no_mkfs, MaterializeLimits::default()).expect("reuse cache after cleanup"),
        cached_base
    );
    assert_eq!(sha256(&cached_base), cached_hash, "cached base changed");
    assert_eq!(sha256(&base), original_base, "preparation base changed");
    assert_eq!(
        sha256(&harness.base_image(&fixture)),
        original_boot,
        "boot base changed"
    );
    assert_eq!(layout_hashes(), original_layout, "OCI layout changed");

    let digest = manifest["layers"][0]["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let blob = layout.join("blobs/sha256").join(digest);
    let mut bytes = fs::read(&blob).unwrap();
    bytes[512] ^= 1;
    fs::write(blob, bytes).unwrap();
    let failed = dir.join("failed.qcow2");
    let error = prepare(&failed, OciLimits::default(), MaterializeLimits::default())
        .expect_err("corrupt layer must fail in guest");
    assert!(error.cause.contains("digest mismatch"), "{error}");
    assert!(!failed.exists(), "corrupt input published an image");
    let error = cached(no_vm(), &no_mkfs, MaterializeLimits::default())
        .expect_err("corrupt layer must not hit the cache");
    assert!(error.cause.contains("digest mismatch"), "{error}");
    assert_eq!(sha256(&cached_base), cached_hash, "cached base changed");
    fs::set_permissions(
        cached_base.parent().unwrap(),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}
pub(crate) fn consumer_api(harness: &Harness) {
    let fixture = harness.control_fixture();
    let helper =
        PathBuf::from(env::var_os("NESTLET_OCI_HELPER").expect("static guest helper required"));
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let run = |program: &str, args: &[&std::ffi::OsStr]| {
        let output = Command::new(executable(program))
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{program}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let layout_root = oci_fixture(dir);
    let layout = layout_root.join("layout");
    // The preparation guest is the control guest plus the helper executable.
    fs::copy(&helper, dir.join("nestlet-oci-prepare")).unwrap();
    let initramfs = dir.join("initramfs.cpio.gz");
    fs::copy(fixture.join("initramfs.cpio.gz"), &initramfs).unwrap();
    let appended = Command::new(executable("bash"))
        .args(["-c", "set -euo pipefail; printf 'nestlet-oci-prepare\\n' | cpio -o -H newc 2>/dev/null | gzip -n >> \"$1\"", "bash"])
        .arg(&initramfs)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(appended.status.success(), "append helper");
    let raw = dir.join("blank.raw");
    fs::File::create(&raw)
        .unwrap()
        .set_len(128 * 1024 * 1024)
        .unwrap();
    run(
        "mkfs.ext4",
        &["-q".as_ref(), "-F".as_ref(), raw.as_os_str()],
    );
    let blank = dir.join("blank.qcow2");
    harness.disk_from_raw(&raw, &blank);
    let cache = dir.join("cache");
    fs::create_dir(&cache).unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();

    // The documented short path.
    let assets = HostAssets::new(
        harness.kernel(&fixture),
        &initramfs,
        harness.base_image(&fixture),
        &blank,
        &cache,
        harness.host_backend(),
    );
    let host = Host::new(assets.clone()).unwrap();
    let image = host.prepare(&layout).unwrap();
    assert_eq!(
        image.default_argv(),
        Some(vec!["/workload".to_owned(), "sentinel".to_owned()])
    );
    let mut first = host.start(&image).unwrap();
    let context = first
        .run(["/workload", "context"], RunOptions::default())
        .unwrap();
    assert_eq!(context.status, ExitStatus::Code(0));
    assert_eq!(context.stdout, b"cwd=/ uid=0 gid=0 FIXTURE=oci EXTRA=\n");
    assert!(context.stderr.is_empty());
    let overridden = first
        .run(
            ["/workload", "context"],
            RunOptions {
                env: vec![("EXTRA".into(), "yes".into())],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(overridden.stdout.ends_with(b"EXTRA=yes\n"));
    // Neither preparation, start nor run applied the image's ENTRYPOINT/CMD.
    let untouched = first
        .run(["/workload", "check-no-entrypoint"], RunOptions::default())
        .unwrap();
    assert_eq!(untouched.status, ExitStatus::Code(0));
    let written = first
        .run(["/workload", "write-private"], RunOptions::default())
        .unwrap();
    assert_eq!(written.status, ExitStatus::Code(0));
    let changed = first
        .run(["/workload", "check-original"], RunOptions::default())
        .unwrap();
    assert_eq!(changed.status, ExitStatus::Code(1));

    // Reuse must work even when building the input filesystem would fail.
    let cache_only = Host::new(HostAssets {
        mkfs_ext4: Some(executable("false")),
        ..assets
    })
    .unwrap();
    let again = cache_only.prepare(&layout).unwrap();
    assert_eq!(again.disk(), image.disk());
    assert_eq!(again.manifest_digest(), image.manifest_digest());
    let mut second = host.start(&again).unwrap();
    let isolated = second
        .run(["/workload", "check-original"], RunOptions::default())
        .unwrap();
    assert_eq!(isolated.status, ExitStatus::Code(0));
    first.stop().unwrap();
    second.stop().unwrap();
}
