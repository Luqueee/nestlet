use crate::common::finish_network_test;
use crate::harness::{Harness, executable, sha256};
use nestlet_runtime::{
    ExitStatus, LogMode, NetworkConfig, ProcessOutcome, ProcessRequest, ProxyConfig, TcpForward,
    Workspace, WorkspaceConfig, WorkspaceProcessRequest,
};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddrV4, TcpListener, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
pub(crate) fn workspace_network_offline(harness: &Harness) {
    let fixture = harness.control_fixture();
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
    harness.disk_from_raw(&raw, &disk);
    let original_disk = sha256(&disk);
    fs::create_dir(root.join("rootfs/etc")).unwrap();
    fs::write(
        root.join("rootfs/etc/resolv.conf"),
        format!(
            "nameserver {}\noptions timeout:1 attempts:1\n",
            harness.guest_ipv4()
        ),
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
    harness.disk_from_raw(&raw, &dns_disk);
    let original_dns_disk = sha256(&dns_disk);
    let original_base = sha256(&harness.base_image(&fixture));

    let outbound = TcpListener::bind("127.0.0.1:0").unwrap();
    outbound.set_nonblocking(true).unwrap();
    let outbound_port = outbound.local_addr().unwrap().port();
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint: SocketAddrV4 = reserved.local_addr().unwrap().to_string().parse().unwrap();
    let config = |network| WorkspaceConfig {
        filesystems: Vec::new(),
        run_root: None,
        network,
        ..harness.workspace(&fixture)
    };
    let network = || {
        Some(NetworkConfig {
            forwards: vec![TcpForward {
                host: endpoint,
                guest: SocketAddrV4::new(harness.guest_ipv4(), 8080),
            }],
            // The guest talks to lab services on the host's 127.0.0.1 through 10.0.2.2.
            host_loopback: true,
            ..Default::default()
        })
    };
    let error = Workspace::start_with_workspace_disk(config(network()), &disk).unwrap_err();
    harness.assert_forward_collision_diagnostic(&error.cause, endpoint);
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
    assert_eq!(sha256(&harness.base_image(&fixture)), original_base);
}

pub(crate) fn workspace_default_dns(harness: &Harness) {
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
    let fixture = harness.control_fixture();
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
        harness.disk_from_raw(&raw, &disk);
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
        filesystems: Vec::new(),
        run_root: None,
        initramfs: initramfs.clone(),
        network,
        ..harness.workspace(&fixture)
    };
    let network = || {
        Some(NetworkConfig {
            forwards: vec![],
            // The guest talks to lab services on the host's 127.0.0.1 through 10.0.2.2.
            host_loopback: true,
            ..Default::default()
        })
    };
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
    harness.disk_to_raw(&exported, &exported_raw);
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
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains(&format!("nameserver {}", harness.resolver()))
    );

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
pub(crate) fn local_dns_http_https_and_proxy(harness: &Harness) {
    network_test(harness, false);
}

pub(crate) fn default_dns_forwarder(harness: &Harness) {
    network_test(harness, true);
}

fn network_test(harness: &Harness, default_dns: bool) {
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
    let fixture = harness.control_fixture();
    let helper = PathBuf::from(
        env::var_os("NESTLET_NETWORK_HELPER")
            .expect("set NESTLET_NETWORK_HELPER to the built network fixture executable"),
    );
    let base_image = harness.base_image(&fixture);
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
    let proxy = format!("http://{}:{}", harness.host_ipv4(), fields[4]);
    let mut workspace = Workspace::start(WorkspaceConfig {
        filesystems: Vec::new(),
        run_root: None,
        network: Some(NetworkConfig {
            forwards: vec![],
            // The guest talks to lab services on the host's 127.0.0.1 through 10.0.2.2.
            host_loopback: true,
            ..Default::default()
        }),
        proxy: Some(ProxyConfig {
            http: Some(proxy.clone()),
            https: Some(proxy),
            no_proxy: None,
        }),
        ..harness.workspace(&fixture)
    })
    .expect("networked machine failed to start");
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

pub(crate) fn forwarding_collision_and_isolation(harness: &Harness) {
    let fixture = harness.control_fixture();

    // Explicit fixed ports: the backend, not the test, acquires the forward listeners.
    let first: SocketAddrV4 = "127.0.0.1:38191".parse().unwrap();
    let second: SocketAddrV4 = "127.0.0.1:38192".parse().unwrap();
    let occupied = TcpListener::bind("127.0.0.1:0").expect("cannot bind collision listener");
    let collision: SocketAddrV4 = occupied.local_addr().unwrap().to_string().parse().unwrap();
    let config = |host| WorkspaceConfig {
        filesystems: Vec::new(),
        run_root: None,
        network: Some(NetworkConfig {
            forwards: vec![TcpForward {
                host,
                guest: SocketAddrV4::new(harness.guest_ipv4(), 8080),
            }],
            ..Default::default()
        }),
        ..harness.workspace(&fixture)
    };
    let error = Workspace::start(config(collision)).unwrap_err();
    assert!(error.cause.contains(&collision.to_string()), "{error}");
    harness.assert_forward_collision_diagnostic(&error.cause, collision);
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

    let mut a = Workspace::start(config(first)).expect("first machine failed");
    let a_dir = a.directory().to_owned();
    let mut b = None;
    let mut directories = vec![a_dir.clone()];
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        b = Some(Workspace::start(config(second)).expect("second machine failed"));
        let b = b.as_mut().unwrap();
        let b_dir = b.directory().to_owned();
        directories.push(b_dir.clone());
        assert_eq!(a.forwarded_endpoints(), &[first]);
        assert_eq!(b.forwarded_endpoints(), &[second]);

        // A forwarding listener alone must not imply that the guest API is ready.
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
