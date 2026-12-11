use nestlet_runtime::{
    ExitStatus, LogMode, NetworkConfig, ProcessOutcome, ProcessRequest, ProxyConfig, TcpForward,
    Workspace, WorkspaceConfig,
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
        qemu: executable("qemu-system-x86_64"),
        qemu_img: executable("qemu-img"),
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
        qemu: executable("qemu-system-x86_64"),
        qemu_img: executable("qemu-img"),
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
        qemu: executable("qemu-system-x86_64"),
        qemu_img: executable("qemu-img"),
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
        qemu: executable("qemu-system-x86_64"),
        qemu_img: executable("qemu-img"),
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
        qemu: executable("qemu-system-x86_64"),
        qemu_img: executable("qemu-img"),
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
