use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use nestlet_runtime::{NetworkConfig, Platform, StartError, TcpForward, Workspace};

use crate::harness::{Case, Harness, Tier};
use crate::scripted::{Behavior, ScriptedBackend};

fn setup(behavior: Behavior) -> (tempfile::TempDir, Arc<ScriptedBackend>, Harness) {
    let fixture = tempfile::tempdir().unwrap();
    fs::write(fixture.path().join("base.qcow2"), b"base image").unwrap();
    let backend = Arc::new(ScriptedBackend::new(behavior));
    let harness = Harness::scripted(backend.clone(), Platform::LINUX_AARCH64);
    (fixture, backend, harness)
}

fn config(harness: &Harness, fixture: &tempfile::TempDir) -> nestlet_runtime::WorkspaceConfig {
    let mut config = harness.workspace(fixture.path());
    config.startup_timeout = Duration::from_millis(100);
    config.shutdown_timeout = Duration::from_millis(100);
    config
}

fn rejected(error: &StartError, expected: &str) -> bool {
    error.cause.contains(expected)
        && error.cleanup.is_none()
        && error.pending.is_none()
        && error.preparation.is_none()
}

fn cleaned(workspace: &mut Workspace, directory: &std::path::Path) -> bool {
    matches!(workspace.is_running(), Ok(false)) && !directory.exists()
}

fn ready_and_cleanup(_: &Harness) {
    let (fixture, _, harness) = setup(Behavior::Ready);
    crate::guest::ready_and_owned_cleanup(config(&harness, &fixture));
}

fn failed_readiness(behavior: Behavior, expected: &str, wrong: &str) {
    let (fixture, backend, harness) = setup(behavior);
    let started = Instant::now();
    let error = Workspace::start(config(&harness, &fixture)).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(rejected(&error, expected), "{error}");
    assert!(
        !rejected(&error, wrong),
        "a different failure must not satisfy the validator"
    );
    let directories = backend.directories.lock().unwrap();
    assert_eq!(directories.len(), 1);
    assert!(!directories[0].exists());
}
fn premature_exit(_: &Harness) {
    failed_readiness(
        Behavior::ExitBeforeReady,
        "exited before readiness",
        "invalid readiness",
    );
}
fn invalid_readiness(_: &Harness) {
    failed_readiness(
        Behavior::InvalidReady,
        "invalid readiness",
        "deadline exceeded",
    );
}
fn never_ready(_: &Harness) {
    failed_readiness(
        Behavior::NeverReady,
        "deadline exceeded",
        "exited before readiness",
    );
}

fn bounded_stop(_: &Harness) {
    let (fixture, _, harness) = setup(Behavior::Ready);
    let mut workspace = Workspace::start(config(&harness, &fixture)).unwrap();
    let directory = workspace.directory().to_owned();
    assert!(workspace.is_running().unwrap());
    assert_eq!(
        fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(directory.join(harness.overlay_file()).is_file());
    assert!(
        !cleaned(&mut workspace, &directory),
        "a running instance must not pass cleanup validation"
    );
    let started = Instant::now();
    workspace.stop().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(cleaned(&mut workspace, &directory));
}

fn unconfirmed_stop(_: &Harness) {
    let (fixture, backend, harness) = setup(Behavior::IgnoreTerminate);
    let mut workspace = Workspace::start(config(&harness, &fixture)).unwrap();
    let directory = workspace.directory().to_owned();
    let started = Instant::now();
    let error = workspace.stop().unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(error.to_string().contains("reap"));
    assert!(workspace.is_running().unwrap());
    assert!(directory.is_dir());
    assert!(
        !cleaned(&mut workspace, &directory),
        "successful termination cannot be claimed while still running"
    );
    backend.release();
    workspace.stop().unwrap();
    assert!(cleaned(&mut workspace, &directory));
}

fn independent_instances(_: &Harness) {
    let (fixture, _, harness) = setup(Behavior::Ready);
    let mut first = Workspace::start(config(&harness, &fixture)).unwrap();
    let mut second = Workspace::start(config(&harness, &fixture)).unwrap();
    let first_dir = first.directory().to_owned();
    let second_dir = second.directory().to_owned();
    assert_ne!(first_dir, second_dir);
    assert!(first_dir.is_dir() && second_dir.is_dir());
    let overlay = harness.overlay_file();
    fs::write(first_dir.join(&overlay), b"first").unwrap();
    assert_eq!(fs::read(second_dir.join(&overlay)).unwrap(), b"base image");
    first.stop().unwrap();
    assert!(cleaned(&mut first, &first_dir));
    assert!(second_dir.is_dir() && second.is_running().unwrap());
    assert!(!cleaned(&mut second, &second_dir));
    second.stop().unwrap();
    assert!(cleaned(&mut second, &second_dir));
}

fn early_rejection(_: &Harness) {
    let (fixture, backend, harness) = setup(Behavior::Ready);
    let mut unsupported = config(&harness, &fixture);
    unsupported.base_image = fixture.path().join("missing");
    unsupported.platform = Platform::LINUX_X86_64;
    let error = Workspace::start(unsupported).unwrap_err();
    assert!(rejected(&error, "does not support platform"), "{error}");
    assert!(!rejected(&error, "preparation"));
    let mut forwards = config(&harness, &fixture);
    forwards.base_image = fixture.path().join("missing");
    forwards.network = Some(NetworkConfig {
        forwards: vec![TcpForward {
            host: "127.0.0.1:1234".parse().unwrap(),
            guest: "192.0.2.10:80".parse().unwrap(),
        }],
        ..Default::default()
    });
    let error = Workspace::start(forwards).unwrap_err();
    assert!(
        rejected(&error, "does not support host forwards"),
        "{error}"
    );
    assert!(!rejected(&error, "preparation"));
    assert_eq!(backend.overlays.load(Ordering::SeqCst), 0);
    assert_eq!(backend.launches.load(Ordering::SeqCst), 0);
    assert!(backend.directories.lock().unwrap().is_empty());
}

fn cleanup_fault(_: &Harness) {
    let (fixture, _, harness) = setup(Behavior::Ready);
    let mut workspace = Workspace::start(config(&harness, &fixture)).unwrap();
    let directory = workspace.directory().to_owned();
    let moved = directory.with_extension("moved");
    fs::rename(&directory, &moved).unwrap();
    let error = workspace.stop().unwrap_err();
    assert!(error.to_string().contains("ownership"), "{error}");
    assert!(moved.is_dir());
    fs::rename(&moved, &directory).unwrap();
    workspace.stop().unwrap();
    assert!(cleaned(&mut workspace, &directory));
}

pub fn scripted_cases() -> Vec<Case> {
    [
        ("ready_and_owned_cleanup", ready_and_cleanup as fn(&Harness)),
        ("premature_exit", premature_exit),
        ("invalid_readiness", invalid_readiness),
        ("never_ready_bounded", never_ready),
        ("bounded_stop", bounded_stop),
        ("unconfirmed_stop_retains_resources", unconfirmed_stop),
        ("independent_instances", independent_instances),
        ("unsupported_configuration_rejected_early", early_rejection),
        ("cleanup_ownership_fault", cleanup_fault),
    ]
    .into_iter()
    .map(|(name, run)| Case {
        name,
        tier: Tier::Lifecycle,
        requires: &[],
        run,
    })
    .collect()
}
