//! Cases for the macOS guest: a sealed bundle, per-instance clones, the Darwin agent and the
//! framework's concurrent-guest limit. Each start verifies the whole bundle, so these cases
//! take minutes on a large disk (see docs/macos).

use crate::harness::Harness;
use nestlet_runtime::{
    ExitStatus, LogMode, ProcessOutcome, ProcessRequest, Workspace, WorkspaceProcessRequest,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const CONTROL: Duration = Duration::from_secs(60);

/// Name, length and modification time of each file of the bundle, to prove it is only read.
fn bundle_state(bundle: &Path) -> Vec<(String, u64, SystemTime)> {
    let mut files: Vec<_> = fs::read_dir(bundle)
        .expect("read the bundle directory")
        .map(|entry| {
            let entry = entry.unwrap();
            let metadata = entry.metadata().unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                metadata.len(),
                metadata.modified().unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

fn start(harness: &Harness) -> Workspace {
    let mut workspace = Workspace::start_macos(harness.macos_config())
        .unwrap_or_else(|error| panic!("macOS guest did not become ready: {error}"));
    workspace
        .enable_control(CONTROL)
        .expect("guest control transition failed");
    assert!(
        workspace
            .is_running()
            .expect("failed to inspect the owned machine")
    );
    workspace
}

struct Finished {
    outcome: ProcessOutcome,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run(workspace: &Workspace, argv: &[&str], cwd: &str, env: &[(&str, &str)]) -> Finished {
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let (out, err) = (stdout.clone(), stderr.clone());
    let process = workspace
        .spawn(
            ProcessRequest {
                argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
                cwd: cwd.to_owned(),
                env: env
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect(),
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
            Duration::from_secs(30),
        )
        .unwrap_or_else(|error| panic!("guest process {argv:?} did not start: {error}"));
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = sender.send(process.wait());
    });
    let outcome = receiver
        .recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("guest process {argv:?} did not complete"));
    let stdout = stdout.lock().unwrap().clone();
    let stderr = stderr.lock().unwrap().clone();
    Finished {
        outcome,
        stdout,
        stderr,
    }
}

pub(crate) fn macos_guest_ready_and_owned_cleanup(harness: &Harness) {
    let bundle = harness.macos_bundle();
    let before = bundle_state(&bundle);
    let mut workspace = Workspace::start_macos(harness.macos_config())
        .unwrap_or_else(|error| panic!("macOS guest did not become ready: {error}"));
    let directory: PathBuf = workspace.directory().to_owned();
    assert!(workspace.is_running().expect("inspect the owned machine"));
    assert!(directory.is_dir());
    workspace.stop().expect("stop the macOS guest");
    assert!(!workspace.is_running().unwrap());
    assert!(!directory.exists(), "instance directory remains");
    assert_eq!(bundle_state(&bundle), before, "the bundle was modified");
}

pub(crate) fn macos_guest_control_and_processes(harness: &Harness) {
    let mut workspace = start(harness);
    let directory = workspace.directory().to_owned();

    let uname = run(&workspace, &["/usr/bin/uname", "-sm"], "/", &[]);
    assert_eq!(uname.outcome, ProcessOutcome::Exited(ExitStatus::Code(0)));
    assert_eq!(uname.stdout, b"Darwin arm64\n");

    let id = run(&workspace, &["/usr/bin/id", "-u"], "/", &[]);
    assert_eq!(id.stdout, b"0\n");

    let failed = run(
        &workspace,
        &["/bin/sh", "-c", "printf out; printf err >&2; exit 7"],
        "/",
        &[],
    );
    assert_eq!(failed.outcome, ProcessOutcome::Exited(ExitStatus::Code(7)));
    assert_eq!(failed.stdout, b"out");
    assert_eq!(failed.stderr, b"err");

    let context = run(
        &workspace,
        &["/bin/sh", "-c", "pwd -P; printf %s \"$NESTLET_TEST_VALUE\""],
        "/usr/bin",
        &[("NESTLET_TEST_VALUE", "explicit-value")],
    );
    assert_eq!(context.stdout, b"/usr/bin\nexplicit-value");

    // A workspace-root command is refused before it reaches the guest, with no fallback.
    let refused = workspace.spawn_workspace(
        WorkspaceProcessRequest {
            argv: vec!["/usr/bin/true".into()],
            cwd: None,
            env: vec![],
            user: None,
            use_proxy: false,
        },
        LogMode::Ignore,
        Duration::from_secs(10),
    );
    let error = refused.err().expect("workspace root must be refused");
    assert!(
        error
            .to_string()
            .contains("does not support workspace execution"),
        "{error}"
    );

    // A running process is stopped and the stop is confirmed.
    let process = workspace
        .spawn(
            ProcessRequest {
                argv: vec!["/bin/sleep".into(), "120".into()],
                cwd: "/".into(),
                env: vec![],
                use_proxy: false,
            },
            LogMode::Ignore,
            Duration::from_secs(30),
        )
        .expect("long process did not start");
    assert!(process.stop(Duration::from_secs(15)).expect("stop request"));
    assert_eq!(
        process.wait(),
        ProcessOutcome::Exited(ExitStatus::Signal(15))
    );

    workspace.stop().expect("stop the macOS guest");
    assert!(!directory.exists());
}

pub(crate) fn macos_concurrent_instances_and_limit(harness: &Harness) {
    let bundle = harness.macos_bundle();
    let before = bundle_state(&bundle);
    let mut first = start(harness);
    let mut second = start(harness);
    assert_ne!(first.directory(), second.directory());

    // Each instance is its own machine with its own disk.
    let marker = run(
        &first,
        &[
            "/bin/sh",
            "-c",
            "echo only-first > /tmp/nestlet-instance-marker",
        ],
        "/",
        &[],
    );
    assert_eq!(marker.outcome, ProcessOutcome::Exited(ExitStatus::Code(0)));
    let absent = run(
        &second,
        &["/bin/sh", "-c", "test ! -e /tmp/nestlet-instance-marker"],
        "/",
        &[],
    );
    assert_eq!(absent.outcome, ProcessOutcome::Exited(ExitStatus::Code(0)));
    let platform_uuid = |workspace: &Workspace| {
        let output = run(
            workspace,
            &["/usr/sbin/ioreg", "-rd1", "-c", "IOPlatformExpertDevice"],
            "/",
            &[],
        );
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.lines()
            .find(|line| line.contains("IOPlatformUUID"))
            .unwrap_or_else(|| panic!("no IOPlatformUUID in {text}"))
            .to_owned()
    };
    assert_ne!(
        platform_uuid(&first),
        platform_uuid(&second),
        "two instances of one bundle share a machine identity"
    );

    // The framework refuses a third guest; nothing is left behind and the others run on.
    let error = match Workspace::start_macos(harness.macos_config()) {
        Ok(mut third) => {
            let _ = third.stop();
            panic!("a third macOS guest started while two were running");
        }
        Err(error) => error,
    };
    assert!(
        error
            .cause
            .contains("maximum supported number of active virtual machines"),
        "{error}"
    );
    assert!(
        error.pending.is_none() && error.cleanup.is_none(),
        "{error}"
    );
    assert!(first.is_running().unwrap() && second.is_running().unwrap());

    let directories = [first.directory().to_owned(), second.directory().to_owned()];
    first.stop().expect("stop the first guest");
    second.stop().expect("stop the second guest");
    assert!(directories.iter().all(|directory| !directory.exists()));
    assert_eq!(bundle_state(&bundle), before, "the bundle was modified");
}
