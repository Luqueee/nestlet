use super::Resources;
use crate::test_support::{mode, symlink};
use nestlet_vmm::sys::{self, LocalStream};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

static NEXT_TEST: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new(script: &str) -> Self {
        // The temporary directory of a macOS user takes half of a socket address.
        let parent = if cfg!(target_os = "macos") {
            "/tmp".into()
        } else {
            std::env::temp_dir()
        };
        let path = parent.join(format!(
            "nestlet-test-{}-{}",
            std::process::id(),
            NEXT_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("base.qcow2"), b"unchanged base").unwrap();
        #[cfg(unix)]
        super::test_support::write_executable(
            &path.join("qemu-img"),
            &format!("#!/bin/sh\n{script}\n"),
        );
        #[cfg(windows)]
        let _ = script;
        Self(path)
    }

    #[cfg(unix)]
    fn prepare(&self) -> Result<Resources, super::PreparationError> {
        Resources::prepare(
            &crate::QemuBackend::new("/bin/true".into(), self.0.join("qemu-img")),
            &self.0.join("base.qcow2"),
            Duration::from_secs(5),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

/// A store whose overlays are plain copies in the raw format.
pub(crate) struct RawDisks;

impl crate::DiskStore for RawDisks {
    fn overlay_format(&self) -> crate::DiskFormat {
        crate::DiskFormat::Raw
    }
    fn create_overlay(
        &self,
        base: &std::path::Path,
        overlay: PathBuf,
        _: Duration,
    ) -> Result<(), crate::ImageError> {
        fs::copy(base, &overlay)
            .map(drop)
            .map_err(|source| crate::ImageError {
                stage: "copy",
                path: overlay,
                source,
                child: None,
                cleanup: None,
            })
    }
    fn convert_overlay(
        &self,
        _: &std::path::Path,
        _: PathBuf,
        _: Duration,
    ) -> Result<(), crate::ImageError> {
        unreachable!("not exercised")
    }
}

#[test]
fn disk_file_names_follow_the_overlay_format() {
    let fixture = Fixture::new("exit 1");
    let base = fixture.0.join("base.qcow2");
    let mut resources = Resources::prepare_with_workspace(
        &RawDisks,
        &base,
        Some(&base),
        false,
        None,
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(resources.overlay_path().file_name().unwrap(), "overlay.raw");
    assert_eq!(
        resources.workspace_overlay().unwrap().file_name().unwrap(),
        "workspace.raw"
    );
    assert!(resources.overlay_path().is_file());
    resources.cleanup().unwrap();
}

#[cfg(unix)]
#[test]
fn instances_own_distinct_overlays_and_listeners() {
    let fixture = Fixture::new(
        "[ \"$1 $2 $3 $4 $5 $6\" = 'create -f qcow2 -F qcow2 -b' ] || exit 1\n[ -f \"$7\" ] || exit 2\nprintf overlay > \"$8\"",
    );
    let mut first = fixture.prepare().unwrap();
    let mut second = fixture.prepare().unwrap();
    assert_ne!(first.directory(), second.directory());
    assert_ne!(first.overlay_path(), second.overlay_path());
    assert_eq!(first.overlay_path().file_name().unwrap(), "overlay.qcow2");
    assert_ne!(first.socket_path(), second.socket_path());
    assert_eq!(mode(first.directory()), 0o700);
    assert_eq!(fs::read(first.overlay_path()).unwrap(), b"overlay");
    let _connection = LocalStream::connect(first.socket_path()).unwrap();
    let first_directory = first.directory().to_owned();
    first.cleanup().unwrap();
    first.cleanup().unwrap();
    assert!(!first_directory.exists());
    assert!(second.overlay_path().exists());
    LocalStream::connect(second.socket_path()).unwrap();
    assert_eq!(
        fs::read(fixture.0.join("base.qcow2")).unwrap(),
        b"unchanged base"
    );
    second.cleanup().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_directory_too_deep_for_a_socket_address_gets_a_connected_control_channel() {
    let fixture = Fixture::new("printf overlay > \"$8\"");
    // Where a machine that outlives its host keeps its files, below a home directory.
    let root = fixture
        .0
        .join("home/someone/.local/state/nestlet/store/machines")
        .join("04c441ad-66bd-461f-a20a-6635cfc3c0ca");
    fs::create_dir_all(&root).unwrap();
    let mut resources = Resources::prepare_with_workspace(
        &crate::QemuBackend::new("/bin/true".into(), fixture.0.join("qemu-img")),
        &fixture.0.join("base.qcow2"),
        None,
        false,
        Some(&root),
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(resources.listener().is_none());
    assert!(resources.control_pair().unwrap().is_some());
    resources.cleanup().unwrap();
}

/// The systems without a control channel to inherit refuse the directory instead.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_directory_too_deep_for_a_socket_address_is_refused_and_its_files_are_kept() {
    let limit = sys::SOCKET_PATH_BYTES;
    let fixture = Fixture::new("exit 1");
    let parent = sys::canonicalize(&fixture.0).unwrap();
    for (length, fits) in [(limit - 1, true), (limit, false)] {
        let around = parent.join("").join("control.sock").as_os_str().len() + 1;
        let directory = parent.join("m".repeat(length - around));
        fs::create_dir(&directory).unwrap();
        for disk in ["overlay.raw", "workspace.raw"] {
            fs::write(directory.join(disk), b"disk").unwrap();
        }
        match Resources::adopt(&directory, "raw") {
            Ok(mut resources) => {
                assert!(fits, "{length}");
                assert_eq!(resources.socket_path().as_os_str().len(), length);
                LocalStream::connect(resources.socket_path()).unwrap();
                resources.cleanup().unwrap();
            }
            Err(error) => {
                assert!(!fits, "{length}: {error}");
                assert!(error.to_string().contains("shorter directory"), "{error}");
                assert!(directory.join("overlay.raw").is_file());
            }
        }
    }

    let root = parent.join("r".repeat(limit - parent.as_os_str().len()));
    let error = Resources::prepare_with_workspace(
        &RawDisks,
        &fixture.0.join("base.qcow2"),
        None,
        false,
        Some(&root),
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert!(error.to_string().contains("shorter directory"), "{error}");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn failed_workspace_overlay_removes_both_partial_images() {
    let fixture = Fixture::new(
        "case \"$8\" in */workspace.qcow2) printf '%s' \"$8\" > \"$(dirname \"$7\")/workspace-path\"; printf partial > \"$8\"; echo workspace-failure >&2; exit 23;; esac\nprintf overlay > \"$8\"",
    );
    let base = fixture.0.join("base.qcow2");
    let error = Resources::prepare_with_workspace(
        &crate::QemuBackend::new("/bin/true".into(), fixture.0.join("qemu-img")),
        &base,
        Some(&base),
        false,
        None,
        Duration::from_secs(5),
    )
    .unwrap_err();
    let overlay = PathBuf::from(fs::read_to_string(fixture.0.join("workspace-path")).unwrap());
    assert!(error.to_string().contains("workspace-failure"));
    assert!(!overlay.parent().unwrap().exists());
    assert_eq!(fs::read(base).unwrap(), b"unchanged base");
}

#[cfg(unix)]
#[test]
fn an_independent_workspace_disk_is_copied_only_from_a_complete_image() {
    let fixture = Fixture::new("printf overlay > \"$8\"");
    let complete = {
        let mut header = [0u8; 104];
        header[..8].copy_from_slice(b"QFI\xfb\0\0\0\x03");
        header
    };
    let with = |offset: usize| {
        let mut header = complete;
        header[offset] = 1;
        header.to_vec()
    };
    let base = fixture.0.join("base.qcow2");
    for (header, copied) in [
        (complete.to_vec(), true),
        (with(15), false), // a backing image
        (with(79), false), // an incompatible feature, such as an external data file
        (b"not an image".to_vec(), false),
    ] {
        fs::write(&base, &header).unwrap();
        let mut resources = Resources::prepare_with_workspace(
            &crate::QemuBackend::new("/bin/true".into(), fixture.0.join("qemu-img")),
            &base,
            Some(&base),
            true,
            None,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(resources.independent_workspace(), copied);
        let disk = fs::read(resources.workspace_overlay().unwrap()).unwrap();
        assert_eq!(disk, if copied { header } else { b"overlay".to_vec() });
        resources.cleanup().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn failed_overlay_removes_partial_resources_and_preserves_cause() {
    let fixture = Fixture::new(
        "printf '%s' \"$8\" > \"$(dirname \"$7\")/overlay-path\"\nprintf partial > \"$8\"\necho deliberate-failure >&2\nexit 23",
    );
    let error = fixture.prepare().unwrap_err().to_string();
    let overlay = PathBuf::from(fs::read_to_string(fixture.0.join("overlay-path")).unwrap());
    assert!(error.contains("create overlay"));
    assert!(error.contains("deliberate-failure"));
    assert!(!overlay.parent().unwrap().exists());
    assert_eq!(
        fs::read(fixture.0.join("base.qcow2")).unwrap(),
        b"unchanged base"
    );
}

#[cfg(unix)]
#[test]
fn preparation_reports_original_and_cleanup_failures() {
    let fixture = Fixture::new(
        "dir=$(dirname \"$8\")\nprintf '%s' \"$dir\" > \"$(dirname \"$7\")/instance-path\"\nmv \"$dir\" \"$dir.saved\"\nmkdir \"$dir\"\nprintf foreign > \"$dir/foreign\"\necho deliberate-failure >&2\nexit 23",
    );
    let mut error = fixture.prepare().unwrap_err();
    let directory = PathBuf::from(fs::read_to_string(fixture.0.join("instance-path")).unwrap());
    assert!(error.to_string().contains("deliberate-failure"));
    assert!(error.to_string().contains("cleanup failed"));
    assert!(error.to_string().contains(directory.to_str().unwrap()));
    assert_eq!(fs::read(directory.join("foreign")).unwrap(), b"foreign");
    let start = Instant::now();
    loop {
        match error.retry_cleanup() {
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && start.elapsed() < Duration::from_secs(2) =>
            {
                std::thread::yield_now()
            }
            Err(error) if error.kind() == std::io::ErrorKind::Other => break,
            result => panic!("replacement retry unexpectedly returned {result:?}"),
        }
    }
    assert_eq!(fs::read(directory.join("foreign")).unwrap(), b"foreign");
    fs::remove_dir_all(&directory).unwrap();
    fs::rename(format!("{}.saved", directory.display()), &directory).unwrap();
    let start = Instant::now();
    loop {
        match error.retry_cleanup() {
            Ok(()) => break,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && start.elapsed() < Duration::from_secs(2) =>
            {
                std::thread::yield_now()
            }
            Err(error) => panic!("cleanup retry failed: {error}"),
        }
    }
    assert!(!directory.exists());
}

#[test]
fn cleanup_rejects_replaced_missing_and_symlink_paths_until_restored() {
    let fixture = Fixture::new("exit 1");
    let base = fixture.0.join("base.qcow2");
    let mut resources = Resources::prepare(&RawDisks, &base, Duration::from_secs(5)).unwrap();
    let directory = resources.directory().to_owned();
    let saved = directory.with_extension("saved");
    fs::rename(&directory, &saved).unwrap();

    assert_eq!(
        resources.cleanup().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("foreign"), b"foreign").unwrap();
    assert!(resources.cleanup().is_err());
    assert_eq!(fs::read(directory.join("foreign")).unwrap(), b"foreign");

    fs::remove_dir_all(&directory).unwrap();
    let target = fixture.0.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("foreign"), b"foreign").unwrap();
    symlink(&target, &directory).unwrap();
    assert!(resources.cleanup().is_err());
    assert_eq!(fs::read(target.join("foreign")).unwrap(), b"foreign");
    #[cfg(unix)]
    fs::remove_file(&directory).unwrap();
    #[cfg(windows)]
    fs::remove_dir(&directory).unwrap();

    fs::rename(&saved, &directory).unwrap();
    resources.cleanup().unwrap();
    assert!(!directory.exists());
    assert_eq!(fs::read(target.join("foreign")).unwrap(), b"foreign");
}

#[cfg(target_os = "linux")]
#[test]
fn failed_directory_handle_open_retains_unverified_resources() {
    const CHILD: &str = "NESTLET_TEST_EXHAUST_DIRECTORY_FDS";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("ulimit -n 64 && exec \"$1\" --exact tests::failed_directory_handle_open_retains_unverified_resources")
            .arg("nestlet-test")
            .arg(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let fixture = Fixture::new("exit 0");
    let mut descriptors = Vec::new();
    loop {
        match fs::File::open("/dev/null") {
            Ok(file) => descriptors.push(file),
            Err(error) => {
                assert_eq!(error.raw_os_error(), Some(24));
                break;
            }
        }
    }
    let result = fixture.prepare();
    drop(descriptors);
    let mut error = result.unwrap_err();
    let message = error.to_string();
    assert!(message.contains("open instance directory"), "{message}");
    let source = std::error::Error::source(&error)
        .unwrap()
        .downcast_ref::<std::io::Error>()
        .unwrap();
    assert_eq!(source.raw_os_error(), Some(24));
    assert!(message.contains("cleanup failed"), "{message}");
    let path = message
        .strip_prefix("open instance directory (")
        .unwrap()
        .split_once("):")
        .unwrap()
        .0;
    let directory = PathBuf::from(path);
    assert!(directory.is_dir());
    assert!(error.retry_cleanup().is_err());
    assert!(directory.is_dir());
    fs::remove_dir(&directory).unwrap();
}

#[cfg(unix)]
#[test]
fn excessive_diagnostics_are_drained_and_bounded() {
    let fixture = Fixture::new(
        "printf 'diagnostic-start ' >&2\nn=0\nwhile [ \"$n\" -lt 6000 ]; do printf '0123456789012345678901234567890123456789\\n' >&2; n=$((n + 1)); done\nexit 23",
    );
    let error = fixture.prepare().unwrap_err().to_string();
    assert!(error.contains("diagnostic-start"));
    assert!(error.contains("exit status: 23"));
    assert!(error.len() < 8500);
}

#[cfg(unix)]
#[test]
fn timeout_reaps_owned_helper_before_cleanup_without_pipe_deadlock() {
    let fixture = Fixture::new(
        "printf '%s' \"$8\" > \"$(dirname \"$7\")/overlay-path\"\nprintf '%s' \"$$\" > \"$(dirname \"$7\")/pid\"\nprintf partial > \"$8\"\nwhile :; do printf 'large diagnostic output 012345678901234567890123456789\\n' >&2; done",
    );
    let started = Instant::now();
    let error = Resources::prepare(
        &crate::QemuBackend::new("/bin/true".into(), fixture.0.join("qemu-img")),
        &fixture.0.join("base.qcow2"),
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(error.to_string().contains("deadline"), "{error}");
    let overlay = PathBuf::from(fs::read_to_string(fixture.0.join("overlay-path")).unwrap());
    let pid = fs::read_to_string(fixture.0.join("pid")).unwrap();
    assert!(!PathBuf::from(format!("/proc/{pid}")).exists());
    assert!(!overlay.parent().unwrap().exists());
    assert_eq!(
        fs::read(fixture.0.join("base.qcow2")).unwrap(),
        b"unchanged base"
    );
}

#[test]
fn instance_directory_is_created_under_the_run_root() {
    let fixture = Fixture::new("exit 1");
    let base = fixture.0.join("base.qcow2");
    let root = fixture.0.join("missing").join("run");
    let mut resources = Resources::prepare_with_workspace(
        &RawDisks,
        &base,
        Some(&base),
        false,
        Some(&root),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(
        resources.directory().parent().unwrap(),
        sys::canonicalize(&root).unwrap()
    );
    assert_eq!(mode(&root), 0o700);
    resources.cleanup().unwrap();
}
