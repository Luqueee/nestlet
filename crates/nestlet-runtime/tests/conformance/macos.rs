//! macOS bundle cases. Gated by `NESTLET_MACOS_BUNDLE`; each case runs one VM at a time because
//! a guest needs about 6 GiB of memory.

use nestlet_runtime::{
    ExitStatus, LogMode, MacosConfig, ProcessOutcome, ProcessRequest, QemuBackend, Workspace,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MARKER: &str = "/tmp/nestlet-conformance-marker";

pub(crate) fn bundle() -> Option<PathBuf> {
    std::env::var_os("NESTLET_MACOS_BUNDLE").map(PathBuf::from)
}

fn start(bundle: &Path) -> Workspace {
    let backend = QemuBackend::new(
        super::registry::executable("qemu-system-x86_64"),
        super::registry::executable("qemu-img"),
    )
    .with_macos();
    let qemu_version = backend.version().expect("query QEMU version");
    Workspace::start_macos(MacosConfig {
        backend: Arc::new(backend),
        bundle: bundle.to_owned(),
        qemu_version,
        startup_timeout: Duration::from_secs(60),
        shutdown_timeout: Duration::from_secs(10),
    })
    .unwrap_or_else(|error| panic!("start_macos: {error}"))
}

fn run(workspace: &Workspace, argv: &[&str]) -> (ProcessOutcome, String) {
    let out = Arc::new(Mutex::new(Vec::new()));
    let sink = out.clone();
    let process = workspace
        .spawn(
            ProcessRequest {
                argv: argv.iter().map(|s| (*s).into()).collect(),
                cwd: "/".into(),
                env: Vec::new(),
                use_proxy: false,
            },
            LogMode::Callbacks {
                stdout: Box::new(move |bytes| {
                    sink.lock().unwrap().extend_from_slice(bytes);
                    Ok(())
                }),
                stderr: Box::new(|_| Ok(())),
            },
            Duration::from_secs(10),
        )
        .unwrap_or_else(|error| panic!("spawn {argv:?}: {error}"));
    let outcome = process.wait();
    let text = String::from_utf8_lossy(&out.lock().unwrap()).into_owned();
    (outcome, text)
}

fn code(outcome: &ProcessOutcome) -> Option<i32> {
    match outcome {
        ProcessOutcome::Exited(ExitStatus::Code(code)) => Some(*code),
        _ => None,
    }
}

fn fingerprint(bundle: &Path) -> Vec<(String, u64, SystemTime)> {
    let mut files: Vec<_> = fs::read_dir(bundle)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                meta.len(),
                meta.modified().unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

/// Restore serves a command as root, the clock is corrected, the next workspace starts from the
/// saved state rather than the previous workspace's disk, the bundle is untouched, and stop
/// removes the private directory.
pub(crate) fn cases(bundle: &Path) {
    let before = fingerprint(bundle);

    let mut first = start(bundle);
    let (outcome, user) = run(&first, &["/usr/bin/id", "-un"]);
    assert_eq!(
        (code(&outcome), user.trim()),
        (Some(0), "root"),
        "{outcome:?}"
    );
    let (outcome, seconds) = run(&first, &["/bin/date", "+%s"]);
    assert_eq!(code(&outcome), Some(0));
    let host = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let guest: i64 = seconds.trim().parse().unwrap();
    assert!(
        (host - guest).abs() <= 3,
        "guest clock off by {}s",
        host - guest
    );
    let (outcome, _) = run(&first, &["/usr/bin/touch", MARKER]);
    assert_eq!(code(&outcome), Some(0));
    let directory = first.directory().to_owned();
    first.stop().unwrap();
    assert!(!directory.exists(), "stop left {}", directory.display());

    let mut second = start(bundle);
    let (outcome, _) = run(&second, &["/bin/test", "!", "-e", MARKER]);
    assert_eq!(
        code(&outcome),
        Some(0),
        "a previous workspace's write is visible"
    );
    second.stop().unwrap();

    assert_eq!(fingerprint(bundle), before, "the bundle changed");
}
