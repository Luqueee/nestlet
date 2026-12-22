use crate::common::finish_network_test;
use crate::harness::{Harness, executable, sha256};
use nestlet_runtime::{
    ExitStatus, LogMode, ProcessOutcome, ProcessRequest, ProxyConfig, Workspace, WorkspaceConfig,
    WorkspaceProcessRequest,
};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
fn control_fixture(harness: &Harness) -> (Workspace, PathBuf, Vec<u8>) {
    let fixture = harness.control_fixture();
    let base_image = harness.base_image(&fixture);
    let original_base = sha256(&base_image);
    let mut workspace =
        Workspace::start(harness.workspace(&fixture)).expect("guest did not become ready");
    workspace
        .enable_control(Duration::from_secs(10))
        .expect("guest control transition failed");
    assert!(
        workspace
            .is_running()
            .expect("failed to inspect the owned machine")
    );
    (workspace, base_image, original_base)
}

pub(crate) fn workspace_exec(harness: &Harness) {
    let fixture = harness.control_fixture();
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
    harness.disk_from_raw(&raw, &base);
    let mut workspace = Workspace::start_with_workspace_disk(
        WorkspaceConfig {
            filesystems: Vec::new(),
            run_root: None,
            proxy: Some(ProxyConfig {
                http: Some("automatic-http".into()),
                https: Some("automatic-https".into()),
                no_proxy: None,
            }),
            ..harness.workspace(&fixture)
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

pub(crate) fn workspace_disk(harness: &Harness) {
    let fixture = harness.control_fixture();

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
    let probe = dir.join("disk-probe");
    // A fixture may ship the probe built for its guest (the aarch64 one does, since a macOS
    // host cannot build Linux programs); otherwise build it for this host's Linux.
    let prebuilt = fixture.join("disk-probe");
    if prebuilt.is_file() {
        fs::copy(&prebuilt, &probe).expect("copy the fixture's disk probe");
    } else {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/control/disk-probe.c");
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
    }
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
    harness.disk_from_raw(&raw, &base);
    let base_hash = sha256(&base);
    let boot = harness.base_image(&fixture);
    let boot_hash = sha256(&boot);
    let config = || WorkspaceConfig {
        filesystems: Vec::new(),
        run_root: None,
        initramfs: initramfs.clone(),
        ..harness.workspace(&fixture)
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
    harness.disk_to_raw(&exported, &exported_raw);
    let output = Command::new(executable("debugfs"))
        .args(["-R", "cat /private"])
        .arg(&exported_raw)
        .output()
        .expect("inspect exported filesystem");
    assert!(output.status.success());
    assert_eq!(output.stdout, b"instance-write\n");
}

pub(crate) fn guest_control(harness: &Harness) {
    let (mut workspace, base_image, original_base) = control_fixture(harness);
    let directory = workspace.directory().to_owned();
    workspace.stop().expect("failed to stop the owned machine");
    assert!(!directory.exists());
    assert_eq!(sha256(&base_image), original_base);
}

pub(crate) fn guest_process_execution(harness: &Harness) {
    let fixture = harness.control_fixture();
    let base_image = harness.base_image(&fixture);
    let original_base = sha256(&base_image);
    let mut workspace = match Workspace::start(harness.workspace(&fixture)) {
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
                "guest did not become ready: {error}; {}",
                cleanup_errors.join("; ")
            );
        }
    };
    let directory = workspace.directory().to_owned();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        workspace
            .enable_control(Duration::from_secs(10))
            .expect("guest control transition failed");
        assert!(
            workspace
                .is_running()
                .expect("failed to inspect the owned machine")
        );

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
            eprintln!("owned machine cleanup failed after test panic: {error}");
        }
        if verification.is_err() {
            eprintln!("cleanup verification failed after test panic");
        }
        std::panic::resume_unwind(panic);
    }
    cleanup.expect("failed to stop the owned machine");
    if let Err(panic) = verification {
        std::panic::resume_unwind(panic);
    }
}
pub(crate) fn guest_ready_and_owned_cleanup(harness: &Harness) {
    let fixture = harness.readiness_fixture();
    let base_image = harness.base_image(&fixture);
    let original_base = sha256(&base_image);
    ready_and_owned_cleanup(harness.workspace(&fixture));
    assert_eq!(
        sha256(&base_image),
        original_base,
        "base image changed during workspace lifecycle"
    );
}

pub(crate) fn ready_and_owned_cleanup(config: WorkspaceConfig) {
    let overlay = format!(
        "overlay.{}",
        config.backend.disks().overlay_format().extension()
    );
    let mut workspace = Workspace::start(config).expect("guest did not become ready");
    let directory = workspace.directory().to_owned();
    assert!(
        workspace
            .is_running()
            .expect("failed to inspect owned machine"),
        "owned machine is not running after guest readiness"
    );
    assert!(directory.join(&overlay).is_file(), "owned overlay missing");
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
            .expect("failed to inspect stopped machine"),
        "owned machine remains running"
    );
    assert!(
        !directory.exists(),
        "owned workspace directory remains after stop"
    );
    workspace
        .stop()
        .expect("stopping an already stopped workspace failed");
}
