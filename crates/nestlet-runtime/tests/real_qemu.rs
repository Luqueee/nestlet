use nestlet_runtime::{
    BackendConfig, ExitStatus, GuestOciPreparation, Host, HostAssets, InputLimits, LogMode,
    MachineResources, MaterializeLimits, NetworkConfig, OciLimits, Platform, ProcessOutcome,
    ProcessRequest, ProxyConfig, QemuBackend, RunOptions, TcpForward, Workspace, WorkspaceConfig,
    WorkspaceProcessRequest, prepare_cached_guest_oci, prepare_guest_oci,
};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddrV4, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

fn executable(name: &str) -> PathBuf {
    env::split_paths(&env::var_os("PATH").expect("PATH is required for the real QEMU smoke test"))
        .map(|dir| dir.join(name))
        .find(|path| {
            fs::metadata(path).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
        .unwrap_or_else(|| panic!("required executable {name} not found on PATH"))
}

fn sha256(path: &Path) -> Vec<u8> {
    let output = Command::new(executable("sha256sum"))
        .arg(path)
        .output()
        .expect("failed to run sha256sum");
    assert!(
        output.status.success(),
        "sha256sum failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn control_fixture() -> (Workspace, PathBuf, Vec<u8>) {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE")
            .expect("set NESTLET_CONTROL_SMOKE_FIXTURE to the built control fixture directory"),
    );
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .expect("failed to check fixture checksums");
    assert!(
        checksums.status.success(),
        "fixture checksum verification failed: {}{}",
        String::from_utf8_lossy(&checksums.stdout),
        String::from_utf8_lossy(&checksums.stderr)
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("real QEMU smoke requires accessible /dev/kvm");
    let base_image = fixture.join("base.qcow2");
    let original_base = sha256(&base_image);
    let mut workspace = Workspace::start(WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: fixture.join("initramfs.cpio.gz"),
        base_image: base_image.clone(),
        network: None,
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    })
    .expect("real QEMU guest did not become ready");
    workspace
        .enable_control(Duration::from_secs(10))
        .expect("guest control transition failed");
    assert!(workspace.is_running().expect("failed to inspect QEMU"));
    (workspace, base_image, original_base)
}

#[test]
#[ignore = "requires QEMU/KVM and a control fixture built with the current agent"]
fn real_qemu_workspace_exec() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE").expect("control fixture required"),
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("disk");
    fs::create_dir_all(root.join("rootfs/work")).unwrap();
    fs::create_dir_all(root.join("rootfs/other")).unwrap();
    fs::create_dir_all(root.join("rootfs/etc")).unwrap();
    fs::write(
        root.join("rootfs/etc/passwd"),
        b"guest:x:1234:2345::/work:/bin/sh\n",
    )
    .unwrap();
    fs::write(
        root.join("rootfs/etc/group"),
        b"guest:x:2345:\nextra:x:3456:guest\n",
    )
    .unwrap();
    fs::copy(fixture.join("root/process"), root.join("rootfs/process")).unwrap();
    fs::copy(fixture.join("root/process"), root.join("rootfs/suid")).unwrap();
    let metadata = br#"{"version":1,"config":{"config":{"Env":["NESTLET_TEST_VALUE=default","http_proxy=image","OTHER=keep"],"WorkingDir":"/work","User":"1234:2345","Entrypoint":["/process"],"Cmd":["sentinel"]}}}"#;
    fs::write(root.join("nestlet-oci-metadata.json"), metadata).unwrap();
    fs::write(
        root.join("nestlet-oci-metadata.size"),
        metadata.len().to_string(),
    )
    .unwrap();
    let raw = temp.path().join("workspace.raw");
    fs::File::create(&raw)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();
    let status = Command::new(executable("mkfs.ext4"))
        .args(["-q", "-F", "-d"])
        .arg(&root)
        .arg(&raw)
        .status()
        .unwrap();
    assert!(status.success());
    for operation in [
        "set_inode_field /rootfs/suid uid 0",
        "set_inode_field /rootfs/suid mode 0104755",
    ] {
        let output = Command::new(executable("debugfs"))
            .args(["-w", "-R", operation])
            .arg(&raw)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let base = temp.path().join("workspace.qcow2");
    let status = Command::new(executable("qemu-img"))
        .args(["convert", "-f", "raw", "-O", "qcow2"])
        .arg(&raw)
        .arg(&base)
        .status()
        .unwrap();
    assert!(status.success());
    let mut workspace = Workspace::start_with_workspace_disk(
        WorkspaceConfig {
            backend: Arc::new(QemuBackend::new(
                executable("qemu-system-x86_64"),
                executable("qemu-img"),
            )),
            platform: Platform::LINUX_X86_64,
            resources: MachineResources::default(),
            kernel: fixture.join("bzImage"),
            initramfs: fixture.join("initramfs.cpio.gz"),
            base_image: fixture.join("base.qcow2"),
            network: None,
            proxy: Some(ProxyConfig {
                http: Some("automatic-http".into()),
                https: Some("automatic-https".into()),
                no_proxy: None,
            }),
            startup_timeout: Duration::from_secs(60),
            shutdown_timeout: Duration::from_secs(10),
        },
        &base,
    )
    .unwrap();
    let directory = workspace.directory().to_owned();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace.enable_control(Duration::from_secs(10)).unwrap();
        let run = |cwd: Option<&str>, user: Option<&str>, env: Vec<(String, String)>| {
            let output = Arc::new(Mutex::new(Vec::new()));
            let stdout = output.clone();
            let process = workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/process".into(), "workspace-context".into()],
                        cwd: cwd.map(str::to_owned),
                        env,
                        user: user.map(str::to_owned),
                        use_proxy: false,
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            stdout.lock().unwrap().extend_from_slice(bytes);
                            Ok(())
                        }),
                        stderr: Box::new(|_| Ok(())),
                    },
                    Duration::from_secs(10),
                )
                .expect("workspace exec");
            assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
            output.lock().unwrap().clone()
        };
        assert_eq!(run(None, None, vec![]), b"/work\ndefault\n1234:2345\n");
        assert_eq!(
            run(
                Some("/other"),
                Some("0:0"),
                vec![("NESTLET_TEST_VALUE".into(), "override".into())]
            ),
            b"/other\noverride\n0:0\n"
        );
        assert_eq!(
            run(None, Some("guest"), vec![]),
            b"/work\ndefault\n1234:2345\n"
        );
        let inspect = |mode: &str, user: Option<&str>, env: Vec<(String, String)>| {
            let output = Arc::new(Mutex::new(Vec::new()));
            let stdout = output.clone();
            let process = workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/process".into(), mode.into()],
                        cwd: None,
                        env,
                        user: user.map(str::to_owned),
                        use_proxy: true,
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            stdout.lock().unwrap().extend_from_slice(bytes);
                            Ok(())
                        }),
                        stderr: Box::new(|_| Ok(())),
                    },
                    Duration::from_secs(10),
                )
                .unwrap();
            assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
            output.lock().unwrap().clone()
        };
        assert_eq!(
            inspect("workspace-groups", Some("guest"), vec![]),
            b"1234:2345:3456\n"
        );
        assert_eq!(
            inspect("workspace-groups", Some("guest:guest"), vec![]),
            b"1234:2345\n"
        );
        assert_eq!(inspect("workspace-proxy", None, vec![]), b"HTTP_PROXY=<unset>\nhttp_proxy=image\nHTTPS_PROXY=automatic-https\nhttps_proxy=automatic-https\nOTHER=keep\n");
        assert_eq!(inspect("workspace-proxy", None, vec![("HTTP_PROXY".into(), "explicit".into())]), b"HTTP_PROXY=explicit\nhttp_proxy=<unset>\nHTTPS_PROXY=automatic-https\nhttps_proxy=automatic-https\nOTHER=keep\n");
        assert_eq!(
            inspect("workspace-mount", None, vec![]),
            b"nosuid=1 nodev=1\n"
        );
        assert_eq!(inspect("workspace-linux", None, vec![]), b"");
        let ids = Arc::new(Mutex::new(Vec::new()));
        let captured = ids.clone();
        let process = workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec!["/suid".into(), "workspace-ids".into()],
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
        assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
        assert_eq!(&*ids.lock().unwrap(), b"1234:1234:2345:2345\n");
        let stdout = Arc::new(Mutex::new(Vec::new()));
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let out = stdout.clone();
        let err = stderr.clone();
        let process = workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec!["/process".into(), "output".into()],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Callbacks {
                    stdout: Box::new(move |bytes| {
                        out.lock().unwrap().extend_from_slice(bytes);
                        Ok(())
                    }),
                    stderr: Box::new(move |bytes| {
                        err.lock().unwrap().extend_from_slice(bytes);
                        Ok(())
                    }),
                },
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(7)));
        assert_eq!(&*stdout.lock().unwrap(), b"out\0\xff\xe2\x82\xac\n");
        assert_eq!(&*stderr.lock().unwrap(), b"err\n");
        let legacy = workspace
            .spawn(
                ProcessRequest {
                    argv: vec!["/process".into(), "output".into()],
                    cwd: "/".into(),
                    env: vec![],
                    use_proxy: false,
                },
                LogMode::Ignore,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(legacy.wait(), ProcessOutcome::Exited(ExitStatus::Code(7)));
        let sentinel = workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec!["/process".into(), "assert-no-sentinel".into()],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Ignore,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(sentinel.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
        for _ in 0..5 {
            assert_eq!(run(None, None, vec![]), b"/work\ndefault\n1234:2345\n");
        }
        let bad = workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec!["/missing".into()],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Ignore,
                Duration::from_secs(10),
            )
            .err()
            .expect("missing executable rejected");
        assert!(bad.to_string().contains("start rejected"), "{bad}");
        for (cwd, user) in [(Some("/missing"), None), (None, Some("no-such-user"))] {
            let bad = workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/process".into(), "output".into()],
                        cwd: cwd.map(str::to_owned),
                        env: vec![],
                        user: user.map(str::to_owned),
                        use_proxy: false,
                    },
                    LogMode::Ignore,
                    Duration::from_secs(10),
                )
                .err()
                .expect("invalid context rejected");
            assert!(bad.to_string().contains("start rejected"), "{bad}");
        }
        let hold = workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec!["/process".into(), "hold".into()],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Ignore,
                Duration::from_secs(10),
            )
            .unwrap();
        let stopped = std::time::Instant::now();
        assert!(hold.stop(Duration::from_secs(5)).unwrap());
        assert!(
            stopped.elapsed() < Duration::from_millis(500),
            "a process that exits on SIGTERM must not wait for the kill grace: {:?}",
            stopped.elapsed()
        );
        assert_eq!(hold.wait(), ProcessOutcome::Exited(ExitStatus::Signal(15)));

        for which in ["dev", "proc"] {
            for kind in ["symlink", "file"] {
                let fixture_env = vec![
                    ("NESTLET_TEST_MOUNTPOINT".into(), which.into()),
                    ("NESTLET_TEST_KIND".into(), kind.into()),
                ];
                let fixture_command = |mode: &str| {
                    let process = workspace
                        .spawn(
                            ProcessRequest {
                                argv: vec!["/process".into(), mode.into()],
                                cwd: "/".into(),
                                env: fixture_env.clone(),
                                use_proxy: false,
                            },
                            LogMode::Ignore,
                            Duration::from_secs(10),
                        )
                        .unwrap();
                    assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
                };
                fixture_command("mountpoint-prepare");
                let rejected = workspace.spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/process".into(), "mark-workload".into()],
                        cwd: None,
                        env: vec![],
                        user: Some("0:0".into()),
                        use_proxy: false,
                    },
                    LogMode::Ignore,
                    Duration::from_secs(10),
                );
                assert!(rejected.is_err(), "{which} {kind} mountpoint accepted");
                fixture_command("mountpoint-check");
            }
        }
    }));
    finish_network_test(result, &mut [&mut workspace], &[directory]);
}

#[test]
#[ignore = "requires QEMU/KVM, v2 control fixture, static GCC, mkfs.ext4 and qemu-img"]
fn real_qemu_workspace_network_offline() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE").expect("control fixture required"),
    );
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .unwrap();
    assert!(
        checksums.status.success(),
        "fixture checksum verification failed"
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("disk");
    fs::create_dir_all(root.join("rootfs")).unwrap();
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/control/workspace-network.c");
    let output = Command::new(executable("gcc"))
        .args(["-static", "-Os", "-Wall", "-Wextra", "-Werror"])
        .arg(source)
        .arg("-o")
        .arg(root.join("rootfs/workload"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "gcc: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata = br#"{"version":1,"config":{"config":{"WorkingDir":"/","User":"0:0"}}}"#;
    fs::write(root.join("nestlet-oci-metadata.json"), metadata).unwrap();
    fs::write(
        root.join("nestlet-oci-metadata.size"),
        metadata.len().to_string(),
    )
    .unwrap();
    let raw = temp.path().join("workspace.raw");
    fs::File::create(&raw)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();
    assert!(
        Command::new(executable("mkfs.ext4"))
            .args(["-q", "-F", "-d"])
            .arg(&root)
            .arg(&raw)
            .status()
            .unwrap()
            .success()
    );
    let disk = temp.path().join("workspace.qcow2");
    assert!(
        Command::new(executable("qemu-img"))
            .args(["convert", "-f", "raw", "-O", "qcow2"])
            .arg(&raw)
            .arg(&disk)
            .status()
            .unwrap()
            .success()
    );
    let original_disk = sha256(&disk);
    fs::create_dir(root.join("rootfs/etc")).unwrap();
    fs::write(
        root.join("rootfs/etc/resolv.conf"),
        b"nameserver 10.0.2.15\noptions timeout:1 attempts:1\n",
    )
    .unwrap();
    assert!(
        Command::new(executable("mkfs.ext4"))
            .args(["-q", "-F", "-d"])
            .arg(&root)
            .arg(&raw)
            .status()
            .unwrap()
            .success()
    );
    let dns_disk = temp.path().join("workspace-dns.qcow2");
    assert!(
        Command::new(executable("qemu-img"))
            .args(["convert", "-f", "raw", "-O", "qcow2"])
            .arg(&raw)
            .arg(&dns_disk)
            .status()
            .unwrap()
            .success()
    );
    let original_dns_disk = sha256(&dns_disk);
    let original_base = sha256(&fixture.join("base.qcow2"));

    let outbound = TcpListener::bind("127.0.0.1:0").unwrap();
    outbound.set_nonblocking(true).unwrap();
    let outbound_port = outbound.local_addr().unwrap().port();
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint: SocketAddrV4 = reserved.local_addr().unwrap().to_string().parse().unwrap();
    let config = |network| WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: fixture.join("initramfs.cpio.gz"),
        base_image: fixture.join("base.qcow2"),
        network,
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    };
    let network = || {
        Some(NetworkConfig {
            forwards: vec![TcpForward {
                host: endpoint,
                guest: "10.0.2.15:8080".parse().unwrap(),
            }],
        })
    };
    let error = Workspace::start_with_workspace_disk(config(network()), &disk).unwrap_err();
    assert!(
        error.cause.contains("Could not set up host forwarding"),
        "{error}"
    );
    assert!(error.cleanup.is_none(), "{error}");
    assert!(TcpStream::connect_timeout(&endpoint.into(), Duration::from_secs(3)).is_ok());
    drop(reserved);

    let mut disconnected = Workspace::start_with_workspace_disk(config(None), &disk).unwrap();
    let disconnected_dir = disconnected.directory().to_owned();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        disconnected
            .enable_control(Duration::from_secs(10))
            .unwrap();
        assert!(disconnected.forwarded_endpoints().is_empty());
        let process = disconnected
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec![
                        "/workload".into(),
                        "disabled".into(),
                        outbound_port.to_string(),
                    ],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Ignore,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
        assert_eq!(
            outbound.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }));
    finish_network_test(result, &mut [&mut disconnected], &[disconnected_dir]);

    {
        let mut workspace =
            Workspace::start_with_workspace_disk(config(network()), &dns_disk).unwrap();
        let directory = workspace.directory().to_owned();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            workspace.enable_control(Duration::from_secs(10)).unwrap();
            let (sender, receiver) = mpsc::channel();
            let server = workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/workload".into(), "dns-server".into(), "0".into()],
                        cwd: None,
                        env: vec![],
                        user: None,
                        use_proxy: false,
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            sender.send(bytes.to_vec()).map_err(std::io::Error::other)
                        }),
                        stderr: Box::new(|_| Ok(())),
                    },
                    Duration::from_secs(10),
                )
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut ready = Vec::new();
            while ready.len() < 6 {
                ready.extend(
                    receiver
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap(),
                );
            }
            assert_eq!(ready, b"ready\n");
            let client = workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/workload".into(), "dns-resolve".into(), "0".into()],
                        cwd: None,
                        env: vec![],
                        user: None,
                        use_proxy: false,
                    },
                    LogMode::Ignore,
                    Duration::from_secs(10),
                )
                .unwrap();
            assert_eq!(client.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
            assert_eq!(server.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
        }));
        finish_network_test(result, &mut [&mut workspace], &[directory]);
    }

    let mut workspace = Workspace::start_with_workspace_disk(config(network()), &disk).unwrap();
    let directory = workspace.directory().to_owned();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace.enable_control(Duration::from_secs(10)).unwrap();
        assert_eq!(workspace.forwarded_endpoints(), &[endpoint]);
        let (sender, receiver) = mpsc::channel();
        let process = workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec![
                        "/workload".into(),
                        "server".into(),
                        outbound_port.to_string(),
                    ],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Callbacks {
                    stdout: Box::new(move |bytes| {
                        sender.send(bytes.to_vec()).map_err(std::io::Error::other)
                    }),
                    stderr: Box::new(|_| Ok(())),
                },
                Duration::from_secs(10),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut ready = Vec::new();
        while ready.len() < 6 {
            ready.extend(
                receiver
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap(),
            );
        }
        assert_eq!(ready, b"ready\n");
        let (mut connection, _) = outbound
            .accept()
            .expect("guest did not connect to owned endpoint");
        connection
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut message = [0; 9];
        connection.read_exact(&mut message).unwrap();
        assert_eq!(&message, b"outbound\n");
        let mut stream =
            TcpStream::connect_timeout(&endpoint.into(), Duration::from_secs(3)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(b"GET /api HTTP/1.1\r\nHost: guest\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = Vec::new();
        stream.take(4096).read_to_end(&mut response).unwrap();
        assert!(response.starts_with(b"HTTP/1.1 200 OK\r\n"));
        assert!(response.ends_with(b"\r\n\r\nguest-ok\n"));
        assert!(process.stop(Duration::from_secs(5)).unwrap());
        assert_eq!(
            process.wait(),
            ProcessOutcome::Exited(ExitStatus::Signal(15))
        );
        workspace.stop().unwrap();
        assert!(!directory.exists());
        assert!(
            TcpListener::bind(endpoint).is_ok(),
            "forward listener leaked"
        );
    }));
    finish_network_test(result, &mut [&mut workspace], &[directory]);
    assert_eq!(sha256(&disk), original_disk);
    assert_eq!(sha256(&dns_disk), original_dns_disk);
    assert_eq!(sha256(&fixture.join("base.qcow2")), original_base);
}

#[test]
#[ignore = "requires isolated namespaces and real QEMU/KVM; use test-default-dns.sh"]
fn real_qemu_workspace_default_dns() {
    use std::os::unix::fs::symlink;

    for (current, original) in [
        ("/proc/self/ns/net", "/proc/self/fd/9"),
        ("/proc/self/ns/mnt", "/proc/self/fd/8"),
    ] {
        let current = fs::metadata(current).unwrap();
        let original = fs::metadata(original).expect("run through test-default-dns.sh");
        assert_ne!(
            (current.dev(), current.ino()),
            (original.dev(), original.ino())
        );
    }
    let fixture = PathBuf::from(env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE").unwrap());
    assert!(
        Command::new(executable("sha256sum"))
            .args(["-c", "SHA256SUMS"])
            .current_dir(&fixture)
            .status()
            .unwrap()
            .success()
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .unwrap();
    let mut helper = OwnedChild(
        Command::new(env::var_os("NESTLET_NETWORK_HELPER").unwrap())
            .arg("host-default-dns")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = helper.0.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let ready = receiver
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert!(ready.starts_with("READY "), "{ready}");

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("disk");
    fs::create_dir_all(root.join("rootfs")).unwrap();
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/control/workspace-network.c");
    let output = Command::new(executable("gcc"))
        .args(["-static", "-Os", "-Wall", "-Wextra", "-Werror"])
        .arg(source)
        .arg("-o")
        .arg(root.join("rootfs/workload"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let initramfs = temp.path().join("initramfs.cpio.gz");
    fs::copy(fixture.join("initramfs.cpio.gz"), &initramfs).unwrap();
    let output = Command::new(executable("bash"))
        .args([
            "-c",
            "set -euo pipefail; printf 'workload\\n' | cpio -o -H newc 2>/dev/null | gzip -n >> \"$1\"",
            "bash",
        ])
        .arg(&initramfs)
        .current_dir(root.join("rootfs"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "append probe: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata = br#"{"version":1,"config":{"config":{"WorkingDir":"/","User":"0:0"}}}"#;
    fs::write(root.join("nestlet-oci-metadata.json"), metadata).unwrap();
    fs::write(
        root.join("nestlet-oci-metadata.size"),
        metadata.len().to_string(),
    )
    .unwrap();
    let raw = temp.path().join("disk.raw");
    fs::File::create(&raw)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();
    let make_disk = |name: &str| {
        assert!(
            Command::new(executable("mkfs.ext4"))
                .args(["-q", "-F", "-d"])
                .arg(&root)
                .arg(&raw)
                .status()
                .unwrap()
                .success()
        );
        let disk = temp.path().join(format!("{name}.qcow2"));
        assert!(
            Command::new(executable("qemu-img"))
                .args(["convert", "-f", "raw", "-O", "qcow2"])
                .arg(&raw)
                .arg(&disk)
                .status()
                .unwrap()
                .success()
        );
        disk
    };
    let empty = make_disk("empty");
    let etc = root.join("rootfs/etc");
    fs::create_dir(&etc).unwrap();
    fs::write(etc.join("resolv.conf"), b"nameserver 192.0.2.99\n").unwrap();
    let existing = make_disk("existing");
    fs::rename(etc.join("resolv.conf"), etc.join("resolver")).unwrap();
    symlink("resolver", etc.join("resolv.conf")).unwrap();
    let valid = make_disk("valid");
    fs::remove_file(etc.join("resolv.conf")).unwrap();
    symlink("missing", etc.join("resolv.conf")).unwrap();
    let dangling = make_disk("dangling");
    fs::remove_dir_all(&etc).unwrap();
    fs::create_dir(root.join("rootfs/config")).unwrap();
    symlink("config", &etc).unwrap();
    let linked_etc = make_disk("linked-etc");
    fs::remove_file(&etc).unwrap();
    fs::write(&etc, b"not a directory").unwrap();
    let invalid = make_disk("invalid");
    let original = sha256(&empty);
    let config = |network| WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: initramfs.clone(),
        base_image: fixture.join("base.qcow2"),
        network,
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    };
    let network = || Some(NetworkConfig { forwards: vec![] });
    let run = |workspace: &Workspace, mode: &str| {
        let process = workspace
            .spawn_workspace(
                WorkspaceProcessRequest {
                    argv: vec!["/workload".into(), mode.into(), "0".into()],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false,
                },
                LogMode::Ignore,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(
            process.wait(),
            ProcessOutcome::Exited(ExitStatus::Code(0)),
            "{mode}"
        );
    };

    let mut first = Workspace::start_with_workspace_disk(config(network()), &empty).unwrap();
    let mut second = Workspace::start_with_workspace_disk(config(network()), &empty).unwrap();
    let dirs = [first.directory().to_owned(), second.directory().to_owned()];
    let exported = temp.path().join("exported.qcow2");
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        first.enable_control(Duration::from_secs(10)).unwrap();
        second.enable_control(Duration::from_secs(10)).unwrap();
        run(&first, "dns-fallback");
        run(&second, "dns-fallback");
        run(&first, "dns-forward");
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap(),
            "DNS"
        );
        run(&first, "dns-remove");
        run(&first, "dns-absent");
        run(&second, "dns-fallback");
        let probe = second
            .spawn(
                ProcessRequest {
                    argv: vec!["/workload".into(), "dns-unmount".into(), "0".into()],
                    cwd: "/".into(),
                    env: vec![],
                    use_proxy: false,
                },
                LogMode::Ignore,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(probe.wait(), ProcessOutcome::Exited(ExitStatus::Code(0)));
        second
            .finish_workspace_disk(&exported)
            .expect("export workspace disk");
    }));
    finish_network_test(result, &mut [&mut first, &mut second], &dirs);
    assert_eq!(sha256(&empty), original);
    let exported_raw = temp.path().join("exported.raw");
    assert!(
        Command::new(executable("qemu-img"))
            .args(["convert", "-f", "qcow2", "-O", "raw"])
            .arg(&exported)
            .arg(&exported_raw)
            .status()
            .unwrap()
            .success()
    );
    let output = Command::new(executable("debugfs"))
        .args(["-R", "cat /rootfs/etc/resolv.conf"])
        .arg(&exported_raw)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("nameserver 10.0.2.3"));

    for (disk, net, mode) in [
        (&empty, false, "dns-absent"),
        (&existing, true, "dns-existing"),
        (&valid, true, "dns-valid-link"),
        (&dangling, true, "dns-dangling"),
        (&linked_etc, true, "dns-fallback"),
    ] {
        let mut workspace =
            Workspace::start_with_workspace_disk(config(if net { network() } else { None }), disk)
                .unwrap();
        let directory = workspace.directory().to_owned();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            workspace.enable_control(Duration::from_secs(10)).unwrap();
            run(&workspace, mode);
        }));
        finish_network_test(result, &mut [&mut workspace], &[directory]);
    }
    let mut workspace = Workspace::start_with_workspace_disk(config(network()), &invalid).unwrap();
    let directory = workspace.directory().to_owned();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(workspace.enable_control(Duration::from_secs(10)).is_err());
        assert!(
            workspace
                .spawn_workspace(
                    WorkspaceProcessRequest {
                        argv: vec!["/workload".into(), "dns-absent".into(), "0".into()],
                        cwd: None,
                        env: vec![],
                        user: None,
                        use_proxy: false,
                    },
                    LogMode::Ignore,
                    Duration::from_secs(10)
                )
                .is_err()
        );
        assert!(
            workspace
                .spawn(
                    ProcessRequest {
                        argv: vec!["/process".into(), "output".into()],
                        cwd: "/".into(),
                        env: vec![],
                        use_proxy: false,
                    },
                    LogMode::Ignore,
                    Duration::from_secs(10)
                )
                .is_err()
        );
    }));
    finish_network_test(result, &mut [&mut workspace], &[directory]);
    drop(helper);
    assert!(
        std::net::UdpSocket::bind("127.0.0.1:53").is_ok(),
        "DNS listener leaked"
    );
}

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn finish_network_test(
    result: std::thread::Result<()>,
    workspaces: &mut [&mut Workspace],
    directories: &[PathBuf],
) {
    let mut errors = Vec::new();
    for workspace in workspaces {
        if let Err(first) = workspace.stop()
            && let Err(second) = workspace.stop()
        {
            errors.push(format!("first cleanup: {first}; retry: {second}"));
        }
    }
    for directory in directories {
        if directory.exists() {
            errors.push(format!(
                "workspace directory remains: {}",
                directory.display()
            ));
        }
    }
    if let Err(panic) = result {
        for error in &errors {
            eprintln!("cleanup failed after test panic: {error}");
        }
        std::panic::resume_unwind(panic);
    }
    assert!(errors.is_empty(), "cleanup failed: {}", errors.join("; "));
}

#[test]
#[ignore = "requires real QEMU/KVM and the network-client fixture"]
fn real_qemu_local_dns_http_https_and_proxy() {
    network_test(false);
}

#[test]
#[ignore = "requires isolated namespaces and real QEMU/KVM; use test-default-dns.sh"]
fn real_qemu_default_dns_forwarder() {
    network_test(true);
}

fn network_test(default_dns: bool) {
    if default_dns {
        for (current, original) in [
            ("/proc/self/ns/net", "/proc/self/fd/9"),
            ("/proc/self/ns/mnt", "/proc/self/fd/8"),
        ] {
            let current = fs::metadata(current).expect("cannot inspect current namespace");
            let original =
                fs::metadata(original).expect("run default DNS test through test-default-dns.sh");
            assert_ne!(
                (current.dev(), current.ino()),
                (original.dev(), original.ino()),
                "default DNS test requires private network and mount namespaces"
            );
        }
    }
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE")
            .expect("set NESTLET_CONTROL_SMOKE_FIXTURE to the network-client fixture"),
    );
    let helper = PathBuf::from(
        env::var_os("NESTLET_NETWORK_HELPER")
            .expect("set NESTLET_NETWORK_HELPER to the built network fixture executable"),
    );
    let checksum = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .expect("failed to check fixture checksums");
    assert!(
        checksum.status.success(),
        "fixture checksum verification failed"
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("real QEMU smoke requires accessible /dev/kvm");
    let base_image = fixture.join("base.qcow2");
    let original_base = sha256(&base_image);
    let mut helper = OwnedChild(
        Command::new(helper)
            .arg(if default_dns {
                "host-default-dns"
            } else {
                "host"
            })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("failed to start network fixture helper"),
    );
    let stdout = helper.0.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let ready = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("network fixture did not become ready")
        .expect("failed to read network fixture readiness");
    let fields: Vec<_> = ready.split_whitespace().collect();
    assert_eq!(fields.len(), 6, "invalid network fixture readiness");
    assert_eq!(fields[0], "READY");
    let proxy = format!("http://10.0.2.2:{}", fields[4]);
    let mut workspace = Workspace::start(WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: fixture.join("initramfs.cpio.gz"),
        base_image: base_image.clone(),
        network: Some(NetworkConfig { forwards: vec![] }),
        proxy: Some(ProxyConfig {
            http: Some(proxy.clone()),
            https: Some(proxy),
            no_proxy: None,
        }),
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    })
    .expect("networked QEMU failed to start");
    let directory = workspace.directory().to_owned();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace.enable_control(Duration::from_secs(10)).unwrap();
        let mut cases = vec![
            ("direct", "valid"),
            ("proxy", "valid"),
            ("direct", "invalid"),
        ];
        if default_dns {
            cases.push(("default-dns", "valid"));
        }
        for (mode, validation) in cases {
            let output = Arc::new(Mutex::new(Vec::new()));
            let captured = output.clone();
            let stderr = Arc::new(Mutex::new(Vec::new()));
            let errors = stderr.clone();
            let process = workspace
                .spawn(
                    ProcessRequest {
                        argv: if mode == "default-dns" {
                            vec!["/network-client".into(), "default-dns".into()]
                        } else {
                            vec![
                                "/network-client".into(),
                                "guest".into(),
                                fields[1].into(),
                                fields[2].into(),
                                fields[3].into(),
                                fields[5].into(),
                                mode.into(),
                                validation.into(),
                            ]
                        },
                        cwd: "/".into(),
                        env: vec![],
                        use_proxy: mode == "proxy",
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            let mut output = captured.lock().unwrap();
                            if bytes.len() > 1024 - output.len() {
                                return Err(std::io::Error::other("guest output exceeded limit"));
                            }
                            output.extend_from_slice(bytes);
                            Ok(())
                        }),
                        stderr: Box::new(move |bytes| {
                            let mut errors = errors.lock().unwrap();
                            if bytes.len() > 4096 - errors.len() {
                                return Err(std::io::Error::other("guest stderr exceeded limit"));
                            }
                            errors.extend_from_slice(bytes);
                            Ok(())
                        }),
                    },
                    Duration::from_secs(10),
                )
                .expect("failed to start network guest client");
            let (sender, result) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = sender.send(process.wait());
            });
            assert_eq!(
                result
                    .recv_timeout(Duration::from_secs(20))
                    .expect("network guest client timed out"),
                ProcessOutcome::Exited(ExitStatus::Code(0)),
                "guest client failed: {mode} {validation}: {}",
                String::from_utf8_lossy(&stderr.lock().unwrap())
            );
            assert_eq!(&*output.lock().unwrap(), b"guest-network-ok\n");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut dns, mut http, mut connect, mut default_seen) = (0, 0, 0, false);
        while dns < 3 || http < 1 || connect < 1 || (default_dns && !default_seen) {
            let event = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("missing controlled DNS or proxy request")
                .expect("failed to read fixture event");
            match event.as_str() {
                "DNS" => dns += 1,
                "DNS_DEFAULT" if default_dns => default_seen = true,
                "HTTP" => http += 1,
                "CONNECT" => connect += 1,
                _ => panic!("unexpected fixture event: {event}"),
            }
        }
    }));
    finish_network_test(result, &mut [&mut workspace], &[directory]);
    assert_eq!(sha256(&base_image), original_base);
}

#[test]
#[ignore = "requires real QEMU/KVM and rebuilt network-capable control fixture"]
fn real_qemu_forwarding_collision_and_isolation() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE")
            .expect("set NESTLET_CONTROL_SMOKE_FIXTURE to the rebuilt control fixture"),
    );
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .expect("failed to check fixture checksums");
    assert!(
        checksums.status.success(),
        "fixture checksum verification failed"
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("real QEMU smoke requires accessible /dev/kvm");

    // Explicit fixed ports: QEMU, not the test, acquires the forward listeners.
    let first: SocketAddrV4 = "127.0.0.1:38191".parse().unwrap();
    let second: SocketAddrV4 = "127.0.0.1:38192".parse().unwrap();
    let occupied = TcpListener::bind("127.0.0.1:0").expect("cannot bind collision listener");
    let collision: SocketAddrV4 = occupied.local_addr().unwrap().to_string().parse().unwrap();
    let config = |host| WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: fixture.join("initramfs.cpio.gz"),
        base_image: fixture.join("base.qcow2"),
        network: Some(NetworkConfig {
            forwards: vec![TcpForward {
                host,
                guest: "10.0.2.15:8080".parse().unwrap(),
            }],
        }),
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    };
    let error = Workspace::start(config(collision)).unwrap_err();
    assert!(error.cause.contains(&collision.to_string()), "{error}");
    assert!(
        error.cause.contains(&format!(
            "Could not set up host forwarding rule 'tcp:{collision}-10.0.2.15:8080'"
        )),
        "{error}"
    );
    assert!(error.cleanup.is_none(), "{error}");
    let mut connection = TcpStream::connect_timeout(&collision.into(), Duration::from_secs(3))
        .expect("collision listener no longer accepts connections");
    occupied.set_nonblocking(true).unwrap();
    let (mut accepted, _) = occupied
        .accept()
        .expect("collision listener failed to accept");
    connection
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    accepted.write_all(b"alive").unwrap();
    let mut reply = [0; 5];
    connection.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"alive");

    let mut a = Workspace::start(config(first)).expect("first QEMU failed");
    let a_dir = a.directory().to_owned();
    let mut b = None;
    let mut directories = vec![a_dir.clone()];
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        b = Some(Workspace::start(config(second)).expect("second QEMU failed"));
        let b = b.as_mut().unwrap();
        let b_dir = b.directory().to_owned();
        directories.push(b_dir.clone());
        assert_eq!(a.forwarded_endpoints(), &[first]);
        assert_eq!(b.forwarded_endpoints(), &[second]);

        // A QEMU forwarding listener alone must not imply that the guest API is ready.
        let mut stream = TcpStream::connect_timeout(&first.into(), Duration::from_secs(3))
            .expect("forward listener was not established");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                ) => {}
            result => panic!("unexpected response before guest service started: {result:?}"),
        }

        let start_server = |workspace: &mut Workspace| {
            workspace.enable_control(Duration::from_secs(10)).unwrap();
            let (sender, receiver) = mpsc::sync_channel(6);
            let process = workspace
                .spawn(
                    ProcessRequest {
                        argv: vec!["/network-client".into(), "server".into()],
                        cwd: "/".into(),
                        env: vec![],
                        use_proxy: false,
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            sender
                                .try_send(bytes.to_vec())
                                .map_err(std::io::Error::other)
                        }),
                        stderr: Box::new(|_| Ok(())),
                    },
                    Duration::from_secs(10),
                )
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut ready = Vec::new();
            while ready.len() < b"ready\n".len() {
                ready.extend(
                    receiver
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap(),
                );
            }
            assert_eq!(ready, b"ready\n");
            process
        };
        let server_a = start_server(&mut a);
        let server_b = start_server(b);
        let request = |endpoint: SocketAddrV4| {
            let mut stream =
                TcpStream::connect_timeout(&endpoint.into(), Duration::from_secs(3)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
                .write_all(b"GET /api HTTP/1.1\r\nHost: guest\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut response = Vec::new();
            stream.take(4096).read_to_end(&mut response).unwrap();
            assert!(response.starts_with(b"HTTP/1.1 200 OK\r\n"));
            assert!(response.ends_with(b"\r\n\r\nguest-ok\n"));
        };
        request(first);
        request(second);
        drop(server_a);
        a.stop().unwrap();
        assert!(!a_dir.exists());
        assert!(TcpListener::bind(first).is_ok());
        request(second);
        drop(server_b);
        b.stop().unwrap();
        assert!(!b_dir.exists());
        assert!(TcpListener::bind(second).is_ok());
    }));
    let mut workspaces = vec![&mut a];
    if let Some(b) = b.as_mut() {
        workspaces.push(b);
    }
    finish_network_test(result, &mut workspaces, &directories);
}

#[test]
#[ignore = "requires QEMU/KVM, control fixture and a static nestlet-oci-prepare guest executable"]
fn real_qemu_guest_oci_preparation() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE").expect("control fixture required"),
    );
    let helper =
        PathBuf::from(env::var_os("NESTLET_OCI_HELPER").expect("static guest helper required"));
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .unwrap();
    assert!(checksums.status.success(), "fixture checksums failed");
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("accessible KVM required");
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
    let layout_root = dir.join("fixture");
    let build = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oci/build.sh");
    run("bash", &[build.as_os_str(), layout_root.as_os_str()]);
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
    run(
        "qemu-img",
        &[
            "convert".as_ref(),
            "-f".as_ref(),
            "raw".as_ref(),
            "-O".as_ref(),
            "qcow2".as_ref(),
            raw.as_os_str(),
            base.as_os_str(),
        ],
    );
    let config = || WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: initramfs.clone(),
        base_image: fixture.join("base.qcow2"),
        network: None,
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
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
    run(
        "qemu-img",
        &[
            "convert".as_ref(),
            "-f".as_ref(),
            "qcow2".as_ref(),
            "-O".as_ref(),
            "raw".as_ref(),
            exported.as_os_str(),
            exported_raw.as_os_str(),
        ],
    );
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
    run(
        "qemu-img",
        &[
            "convert".as_ref(),
            "-f".as_ref(),
            "raw".as_ref(),
            "-O".as_ref(),
            "qcow2".as_ref(),
            raw.as_os_str(),
            conflicting_base.as_os_str(),
        ],
    );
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
    let original_boot = sha256(&fixture.join("base.qcow2"));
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
        unavailable.backend = Arc::new(QemuBackend::new(
            dir.join("missing-qemu"),
            executable("qemu-img"),
        ));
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
                guest: "10.0.2.15:8080".parse().unwrap(),
            }],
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
        sha256(&fixture.join("base.qcow2")),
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

#[test]
#[ignore = "requires real QEMU/KVM, control fixture, static GCC, cpio, gzip and mkfs.ext4"]
fn real_qemu_workspace_disk() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE")
            .expect("set NESTLET_CONTROL_SMOKE_FIXTURE to the built control fixture directory"),
    );
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .expect("failed to check fixture checksums");
    assert!(
        checksums.status.success(),
        "fixture checksum verification failed: {}{}",
        String::from_utf8_lossy(&checksums.stdout),
        String::from_utf8_lossy(&checksums.stderr)
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("real QEMU smoke requires accessible /dev/kvm");

    let temp = tempfile::tempdir().expect("create private test directory");
    let dir = temp.path();
    let run = |program: &str, args: &[&std::ffi::OsStr]| {
        let output = Command::new(executable(program))
            .args(args)
            .output()
            .unwrap_or_else(|error| panic!("run {program}: {error}"));
        assert!(
            output.status.success(),
            "{program} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/control/disk-probe.c");
    let probe = dir.join("disk-probe");
    run(
        "gcc",
        &[
            "-static".as_ref(),
            "-Os".as_ref(),
            source.as_os_str(),
            "-o".as_ref(),
            probe.as_os_str(),
        ],
    );
    let initramfs = dir.join("initramfs.cpio.gz");
    fs::copy(fixture.join("initramfs.cpio.gz"), &initramfs).unwrap();
    // Append a separate newc archive: do not extract or modify the supplied fixture.
    let output = Command::new(executable("bash"))
        .args([
            "-c",
            "set -euo pipefail; printf 'disk-probe\\n' | cpio -o -H newc 2>/dev/null | gzip -n >> \"$1\"",
            "bash",
        ])
        .arg(&initramfs)
        .current_dir(dir)
        .output()
        .expect("append guest probe");
    assert!(
        output.status.success(),
        "append guest probe: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let root = dir.join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("marker"), b"workspace-base\n").unwrap();
    let raw = dir.join("workspace.raw");
    fs::File::create(&raw)
        .unwrap()
        .set_len(32 * 1024 * 1024)
        .unwrap();
    run(
        "mkfs.ext4",
        &[
            "-q".as_ref(),
            "-F".as_ref(),
            "-d".as_ref(),
            root.as_os_str(),
            raw.as_os_str(),
        ],
    );
    let base = dir.join("workspace.qcow2");
    run(
        "qemu-img",
        &[
            "convert".as_ref(),
            "-f".as_ref(),
            "raw".as_ref(),
            "-O".as_ref(),
            "qcow2".as_ref(),
            raw.as_os_str(),
            base.as_os_str(),
        ],
    );
    let base_hash = sha256(&base);
    let boot = fixture.join("base.qcow2");
    let boot_hash = sha256(&boot);
    let config = || WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: initramfs.clone(),
        base_image: boot.clone(),
        network: None,
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    };
    let mut first =
        Workspace::start_with_workspace_disk(config(), &base).expect("start first workspace");
    let mut second = match Workspace::start_with_workspace_disk(config(), &base) {
        Ok(workspace) => workspace,
        Err(mut error) => {
            let first_cleanup = first.stop();
            let second_cleanup = error.pending.as_mut().map(|workspace| workspace.stop());
            let preparation_cleanup = error
                .preparation
                .as_mut()
                .map(|preparation| preparation.retry_cleanup());
            panic!(
                "start second workspace: {error}; first cleanup: {first_cleanup:?}; \
                 second cleanup: {second_cleanup:?}; preparation cleanup: {preparation_cleanup:?}"
            );
        }
    };
    let directories = [first.directory().to_owned(), second.directory().to_owned()];
    let exported = dir.join("exported.qcow2");
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for workspace in [&mut first, &mut second] {
            workspace.enable_control(Duration::from_secs(10)).unwrap();
        }
        let run_probe = |workspace: &Workspace, mode: &str| {
            let process = workspace
                .spawn(
                    ProcessRequest {
                        argv: vec!["/disk-probe".into(), mode.into()],
                        cwd: "/".into(),
                        env: vec![],
                        use_proxy: false,
                    },
                    LogMode::Inherit,
                    Duration::from_secs(10),
                )
                .expect("start guest disk probe");
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = sender.send(process.wait());
            });
            assert_eq!(
                receiver
                    .recv_timeout(Duration::from_secs(20))
                    .expect("disk probe timed out"),
                ProcessOutcome::Exited(ExitStatus::Code(0)),
                "guest disk probe {mode} failed"
            );
        };
        run_probe(&first, "write");
        run_probe(&second, "read");
        first
            .finish_workspace_disk(&exported)
            .expect("export first workspace disk");
        assert!(!directories[0].exists());
        run_probe(&second, "read");
    }));
    finish_network_test(result, &mut [&mut first, &mut second], &directories);
    assert_eq!(sha256(&base), base_hash, "workspace base changed");
    assert_eq!(sha256(&boot), boot_hash, "boot base changed");
    fs::rename(&base, dir.join("workspace-original.qcow2")).unwrap();
    let exported_raw = dir.join("exported.raw");
    run(
        "qemu-img",
        &[
            "convert".as_ref(),
            "-f".as_ref(),
            "qcow2".as_ref(),
            "-O".as_ref(),
            "raw".as_ref(),
            exported.as_os_str(),
            exported_raw.as_os_str(),
        ],
    );
    let output = Command::new(executable("debugfs"))
        .args(["-R", "cat /private"])
        .arg(&exported_raw)
        .output()
        .expect("inspect exported filesystem");
    assert!(output.status.success());
    assert_eq!(output.stdout, b"instance-write\n");
}

#[test]
#[ignore = "requires real QEMU/KVM and versioned control fixture"]
fn real_qemu_guest_control() {
    let (mut workspace, base_image, original_base) = control_fixture();
    let directory = workspace.directory().to_owned();
    workspace.stop().expect("failed to stop owned QEMU");
    assert!(!directory.exists());
    assert_eq!(sha256(&base_image), original_base);
}

#[test]
#[ignore = "requires real QEMU/KVM and process-capable control fixture"]
fn real_qemu_guest_process_execution() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE")
            .expect("set NESTLET_CONTROL_SMOKE_FIXTURE to the built control fixture directory"),
    );
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .expect("failed to check fixture checksums");
    assert!(
        checksums.status.success(),
        "fixture checksum verification failed: {}{}",
        String::from_utf8_lossy(&checksums.stdout),
        String::from_utf8_lossy(&checksums.stderr)
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("real QEMU smoke requires accessible /dev/kvm");
    let base_image = fixture.join("base.qcow2");
    let original_base = sha256(&base_image);
    let mut workspace = match Workspace::start(WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel: fixture.join("bzImage"),
        initramfs: fixture.join("initramfs.cpio.gz"),
        base_image: base_image.clone(),
        network: None,
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    }) {
        Ok(workspace) => workspace,
        Err(mut error) => {
            let mut cleanup_errors = Vec::new();
            if let Some(workspace) = error.pending.as_mut() {
                let directory = workspace.directory().to_owned();
                if let Err(cleanup) = workspace.stop() {
                    cleanup_errors.push(format!("workspace cleanup retry: {cleanup}"));
                }
                if directory.exists() {
                    cleanup_errors.push(format!(
                        "workspace directory remains: {}",
                        directory.display()
                    ));
                }
            }
            if let Some(preparation) = error.preparation.as_mut() {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                loop {
                    match preparation.retry_cleanup() {
                        Ok(()) => break,
                        Err(cleanup)
                            if cleanup.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(cleanup) => {
                            cleanup_errors.push(format!("preparation cleanup retry: {cleanup}"));
                            break;
                        }
                    }
                }
            }
            if sha256(&base_image) != original_base {
                cleanup_errors.push("base image changed during failed startup".into());
            }
            panic!(
                "real QEMU guest did not become ready: {error}; {}",
                cleanup_errors.join("; ")
            );
        }
    };
    let directory = workspace.directory().to_owned();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace
            .enable_control(Duration::from_secs(10))
            .expect("guest control transition failed");
        assert!(workspace.is_running().expect("failed to inspect QEMU"));

        let run = |mode: &str, cwd: &str, env: Vec<(String, String)>| {
            let stdout = Arc::new(Mutex::new(Vec::new()));
            let stderr = Arc::new(Mutex::new(Vec::new()));
            let output = stdout.clone();
            let errors = stderr.clone();
            let process = workspace
                .spawn(
                    ProcessRequest {
                        argv: vec!["/process".into(), mode.into()],
                        cwd: cwd.into(),
                        env,
                        use_proxy: false,
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            let mut output = output.lock().unwrap();
                            if bytes.len() > 1024 - output.len() {
                                return Err(std::io::Error::other("stdout exceeded test limit"));
                            }
                            output.extend_from_slice(bytes);
                            Ok(())
                        }),
                        stderr: Box::new(move |bytes| {
                            let mut errors = errors.lock().unwrap();
                            if bytes.len() > 1024 - errors.len() {
                                return Err(std::io::Error::other("stderr exceeded test limit"));
                            }
                            errors.extend_from_slice(bytes);
                            Ok(())
                        }),
                    },
                    Duration::from_secs(10),
                )
                .expect("guest process did not start");
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = sender.send(process.wait());
            });
            let result = receiver
                .recv_timeout(Duration::from_secs(10))
                .expect("guest process did not complete");
            let stdout = stdout.lock().unwrap().clone();
            let stderr = stderr.lock().unwrap().clone();
            (result, stdout, stderr)
        };

        let (result, stdout, stderr) = run("output", "/", vec![]);
        assert_eq!(result, ProcessOutcome::Exited(ExitStatus::Code(7)));
        assert_eq!(stdout, b"out\0\xff\xe2\x82\xac\n");
        assert_eq!(stderr, b"err\n");

        let (result, stdout, stderr) = run(
            "context",
            "/dev",
            vec![("NESTLET_TEST_VALUE".into(), "explicit-value".into())],
        );
        assert_eq!(result, ProcessOutcome::Exited(ExitStatus::Code(0)));
        assert_eq!(stdout, b"/dev\nexplicit-value\n");
        assert!(stderr.is_empty());

        let start_hold = |mode: &str| {
            let (sender, receiver) = mpsc::sync_channel(16);
            let stdout = sender.clone();
            let process = workspace
                .spawn(
                    ProcessRequest {
                        argv: vec!["/process".into(), mode.into()],
                        cwd: "/".into(),
                        env: vec![],
                        use_proxy: false,
                    },
                    LogMode::Callbacks {
                        stdout: Box::new(move |bytes| {
                            if bytes.len() > 1024 {
                                return Err(std::io::Error::other("stdout exceeded test limit"));
                            }
                            stdout
                                .try_send((true, bytes.to_vec()))
                                .map_err(std::io::Error::other)
                        }),
                        stderr: Box::new(move |bytes| {
                            if bytes.len() > 1024 {
                                return Err(std::io::Error::other("stderr exceeded test limit"));
                            }
                            sender
                                .try_send((false, bytes.to_vec()))
                                .map_err(std::io::Error::other)
                        }),
                    },
                    Duration::from_secs(10),
                )
                .expect("long-lived guest process did not start");
            (process, receiver)
        };
        let (first, first_output) = start_hold("hold-child");
        let (second, second_output) = start_hold("hold-identified");
        assert_ne!(first.id(), second.id());
        let mut pids = Vec::new();
        for receiver in [first_output, second_output] {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !stdout.ends_with(b"\n") || stderr.len() < 8 {
                let (is_stdout, bytes) = receiver
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .expect("long-lived guest process did not report readiness");
                let target = if is_stdout { &mut stdout } else { &mut stderr };
                assert!(
                    bytes.len() <= 1024 - target.len(),
                    "output exceeded test limit"
                );
                target.extend_from_slice(&bytes);
            }
            let pid: u32 = std::str::from_utf8(&stdout)
                .expect("guest PID is not UTF-8")
                .trim_end_matches('\n')
                .parse()
                .expect("invalid guest PID");
            assert!(pid > 1);
            pids.push(pid);
            assert_eq!(stderr, b"waiting\n");
        }

        let stop_and_wait = |process: nestlet_runtime::Process| {
            assert!(
                process
                    .stop(Duration::from_secs(10))
                    .expect("guest stop failed"),
                "guest termination was not confirmed"
            );
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = sender.send(process.wait());
            });
            assert!(matches!(
                receiver
                    .recv_timeout(Duration::from_secs(10))
                    .expect("guest exit was not observed"),
                ProcessOutcome::Exited(ExitStatus::Signal(_))
            ));
        };
        stop_and_wait(first);
        let (result, stdout, stderr) = run(
            "check-child",
            "/",
            vec![("NESTLET_TEST_CHILD_PID".into(), pids[0].to_string())],
        );
        assert_eq!(
            result,
            ProcessOutcome::Exited(ExitStatus::Code(0)),
            "guest child remained alive"
        );
        assert!(stdout.is_empty());
        assert!(stderr.is_empty());
        let (result, stdout, stderr) = run(
            "check-live",
            "/",
            vec![("NESTLET_TEST_CHILD_PID".into(), pids[1].to_string())],
        );
        assert_eq!(
            result,
            ProcessOutcome::Exited(ExitStatus::Code(0)),
            "independent guest process did not survive"
        );
        assert!(stdout.is_empty());
        assert!(stderr.is_empty());
        stop_and_wait(second);

        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = mpsc::sync_channel(1);
        let mut entered = Some(entered_tx);
        let mut received = 0usize;
        let flood = workspace
            .spawn(
                ProcessRequest {
                    argv: vec!["/process".into(), "flood".into()],
                    cwd: "/".into(),
                    env: vec![],
                    use_proxy: false,
                },
                LogMode::Callbacks {
                    stdout: Box::new(move |bytes| {
                        received += bytes.len();
                        if received > 16 * 1024 * 1024 || bytes.iter().any(|byte| *byte != b'x') {
                            return Err(std::io::Error::other("invalid or excessive flood output"));
                        }
                        if let Some(entered) = entered.take() {
                            entered.send(()).map_err(std::io::Error::other)?;
                            resume_rx
                                .recv_timeout(Duration::from_secs(20))
                                .map_err(std::io::Error::other)?;
                        }
                        Ok(())
                    }),
                    stderr: Box::new(|_| Err(std::io::Error::other("unexpected flood stderr"))),
                },
                Duration::from_secs(10),
            )
            .expect("flood process did not start");
        let (result_tx, result_rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = result_tx.send(flood.wait());
        });
        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("flood callback did not start");
        std::thread::sleep(Duration::from_secs(5));
        resume_tx.send(()).expect("flood callback stopped early");
        let result = result_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("flood observation did not finish");
        assert!(
            matches!(&result, ProcessOutcome::OutputFailure(message) if message.contains("too slow")),
            "flood did not report the slow consumer: {result:?}"
        );

        for (argv, cwd) in [
            (vec!["/missing-nestlet-executable".into()], "/"),
            (
                vec!["/process".into(), "output".into()],
                "/missing-nestlet-directory",
            ),
        ] {
            let error = workspace
                .spawn(
                    ProcessRequest {
                        argv,
                        cwd: cwd.into(),
                        env: vec![],
                        use_proxy: false,
                    },
                    LogMode::Ignore,
                    Duration::from_secs(10),
                )
                .err()
                .expect("invalid guest start unexpectedly succeeded");
            assert!(error.to_string().contains("start rejected"), "{error}");
        }
    }));

    let cleanup = workspace.stop().or_else(|first| {
        workspace.stop().map_err(|second| {
            std::io::Error::other(format!("first cleanup: {first}; retry: {second}"))
        })
    });
    let verification = std::panic::catch_unwind(|| {
        let base_unchanged = sha256(&base_image) == original_base;
        assert!(!directory.exists(), "owned workspace directory remains");
        assert!(base_unchanged, "base image changed");
    });
    if let Err(panic) = result {
        if let Err(error) = &cleanup {
            eprintln!("owned QEMU cleanup failed after test panic: {error}");
        }
        if verification.is_err() {
            eprintln!("cleanup verification failed after test panic");
        }
        std::panic::resume_unwind(panic);
    }
    cleanup.expect("failed to stop owned QEMU");
    if let Err(panic) = verification {
        std::panic::resume_unwind(panic);
    }
}

#[test]
#[ignore = "requires real QEMU/KVM and fixture"]
fn real_qemu_guest_ready_and_owned_cleanup() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_QEMU_SMOKE_FIXTURE")
            .expect("set NESTLET_QEMU_SMOKE_FIXTURE to the built guest fixture directory"),
    );
    let kernel = fixture.join("bzImage");
    let initramfs = fixture.join("initramfs.cpio.gz");
    let base_image = fixture.join("base.qcow2");
    for input in [
        &kernel,
        &initramfs,
        &base_image,
        &fixture.join("SHA256SUMS"),
    ] {
        assert!(
            input.is_file(),
            "required fixture input missing: {}",
            input.display()
        );
    }
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .expect("failed to check fixture checksums");
    assert!(
        checksums.status.success(),
        "fixture checksum verification failed: {}{}",
        String::from_utf8_lossy(&checksums.stdout),
        String::from_utf8_lossy(&checksums.stderr)
    );
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("real QEMU smoke requires accessible /dev/kvm");
    let original_base = sha256(&base_image);
    let config = WorkspaceConfig {
        backend: Arc::new(QemuBackend::new(
            executable("qemu-system-x86_64"),
            executable("qemu-img"),
        )),
        platform: Platform::LINUX_X86_64,
        resources: MachineResources::default(),
        kernel,
        initramfs,
        base_image: base_image.clone(),
        network: None,
        proxy: None,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    };

    let mut workspace = Workspace::start(config).expect("real QEMU guest did not become ready");
    let directory = workspace.directory().to_owned();
    assert!(
        workspace
            .is_running()
            .expect("failed to inspect owned QEMU process"),
        "owned QEMU process is not running after guest readiness"
    );
    assert!(
        directory.join("overlay.qcow2").is_file(),
        "owned overlay missing"
    );
    assert!(
        directory.join("control.sock").exists(),
        "owned control socket missing"
    );

    workspace
        .stop()
        .expect("failed to stop and clean up owned workspace");
    assert!(
        !workspace
            .is_running()
            .expect("failed to inspect stopped QEMU process"),
        "owned QEMU process remains running"
    );
    assert!(
        !directory.exists(),
        "owned workspace directory remains after stop"
    );
    assert_eq!(
        sha256(&base_image),
        original_base,
        "base image changed during workspace lifecycle"
    );
    workspace
        .stop()
        .expect("stopping an already stopped workspace failed");
}

#[test]
#[ignore = "requires QEMU/KVM, control fixture and a static nestlet-oci-prepare guest executable"]
fn real_qemu_consumer_api() {
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE").expect("control fixture required"),
    );
    let helper =
        PathBuf::from(env::var_os("NESTLET_OCI_HELPER").expect("static guest helper required"));
    let checksums = Command::new(executable("sha256sum"))
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture)
        .output()
        .unwrap();
    assert!(checksums.status.success(), "fixture checksums failed");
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
    let layout_root = dir.join("fixture");
    let build = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oci/build.sh");
    run("bash", &[build.as_os_str(), layout_root.as_os_str()]);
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
    run(
        "qemu-img",
        &[
            "convert".as_ref(),
            "-f".as_ref(),
            "raw".as_ref(),
            "-O".as_ref(),
            "qcow2".as_ref(),
            raw.as_os_str(),
            blank.as_os_str(),
        ],
    );
    let cache = dir.join("cache");
    fs::create_dir(&cache).unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();

    // The documented short path.
    let assets = HostAssets::new(
        fixture.join("bzImage"),
        &initramfs,
        fixture.join("base.qcow2"),
        &blank,
        &cache,
        BackendConfig::Qemu {
            qemu: None,
            qemu_img: None,
        },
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
