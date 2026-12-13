use super::*;
use crate::{DirectBoot, DiskAttach, DiskRole, MachineResources};
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "nestlet-vz-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.0.join(name);
        // A separate writer keeps concurrent tests' forked children from
        // inheriting a writable descriptor of an executable (ETXTBSY).
        let status = Command::new("/bin/sh")
            .args(["-c", "printf '%s' \"$1\" > \"$2\"", "writer"])
            .arg(format!("#!/bin/sh\n{body}\n"))
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn disk(path: &str, read_only: bool) -> DiskAttach<'_> {
    DiskAttach {
        path: Path::new(path),
        role: DiskRole::Root,
        format: DiskFormat::Raw,
        read_only,
    }
}

fn spec<'a>(cmdline: &'a str, disks: &'a [DiskAttach<'a>]) -> MachineSpec<'a> {
    MachineSpec {
        platform: Platform::LINUX_AARCH64,
        resources: MachineResources {
            cpus: 2,
            memory_mib: 512,
        },
        boot: DirectBoot {
            kernel: Path::new("/k/Image"),
            initramfs: Path::new("/k/initramfs"),
            cmdline,
        },
        disks,
        network: None,
    }
}

fn wait_exit(machine: &mut dyn Machine) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = machine.exited().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "machine did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn vz_declares_linux_aarch64_a_hypervisor_console_and_no_network() {
    let backend = VzBackend::new("helper".into(), "cp".into());
    let caps = backend.capabilities();
    assert_eq!(caps.platforms, &[Platform::LINUX_AARCH64]);
    assert_eq!(caps.console, "hvc0");
    assert!(caps.user_network.is_none());
    assert_eq!(backend.name(), "vz");
    assert_eq!(backend.disks().overlay_format(), DiskFormat::Raw);
}

#[test]
fn helper_args_carry_resources_boot_and_disks_in_attachment_order() {
    let disks = [
        disk("/d/root.raw", false),
        disk("/d/work.raw", false),
        disk("/d/input.raw", true),
    ];
    let args = helper_args_for(&spec("console=hvc0 panic=-1", &disks));
    assert_eq!(
        strings(&args),
        [
            "--kernel",
            "/k/Image",
            "--initramfs",
            "/k/initramfs",
            "--cmdline",
            "console=hvc0 panic=-1",
            "--cpus",
            "2",
            "--memory-mib",
            "512",
            "--disk",
            "/d/root.raw",
            "--disk",
            "/d/work.raw",
            "--disk",
            "/d/input.raw,ro",
            "--control-socket",
            "/run/control.sock",
        ]
    );
}

fn helper_args_for(spec: &MachineSpec<'_>) -> Vec<OsString> {
    argv::helper_args(spec, Path::new("/run/control.sock")).unwrap()
}

#[test]
fn a_command_line_is_one_argument_whatever_it_contains() {
    let cmdline = "console=hvc0 root=\"/dev/vda 1\" --disk x,ro $HOME 'q' ;|&\n--cpus";
    let args = helper_args_for(&spec(cmdline, &[]));
    let at = args.iter().position(|a| a == "--cmdline").unwrap();
    assert_eq!(args[at + 1], cmdline);
    assert_eq!(args.iter().filter(|a| *a == "--cmdline").count(), 1);
    assert_eq!(args.iter().filter(|a| *a == "--disk").count(), 0);
}

#[test]
fn paths_pass_through_exactly_and_offer_no_network_flag() {
    let odd = OsString::from_vec(b"/d/we ird,\xff\"'.raw".to_vec());
    let path = PathBuf::from(odd.clone());
    let disks = [DiskAttach {
        path: &path,
        role: DiskRole::Root,
        format: DiskFormat::Raw,
        read_only: false,
    }];
    let args = helper_args_for(&spec("c", &disks));
    let at = args.iter().position(|a| a == "--disk").unwrap();
    assert_eq!(args[at + 1], odd);
    assert!(
        !args
            .iter()
            .any(|a| a.to_string_lossy().contains("net") || a.to_string_lossy().contains("forward"))
    );
}

#[test]
fn disks_that_the_helper_would_misread_are_rejected() {
    let ambiguous = [disk("/d/x,ro", false)];
    let error = argv::helper_args(&spec("c", &ambiguous), Path::new("/s")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    // A read-only disk with that name is unambiguous: one suffix is stripped.
    let read_only = [disk("/d/x,ro", true)];
    let args = helper_args_for(&spec("c", &read_only));
    assert!(args.iter().any(|a| a == "/d/x,ro,ro"));

    let qcow2 = [DiskAttach {
        format: DiskFormat::Qcow2,
        ..disk("/d/x.qcow2", false)
    }];
    let error = argv::helper_args(&spec("c", &qcow2), Path::new("/s")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("raw"));
}

#[test]
fn launch_passes_the_arguments_to_the_helper() {
    let dir = Dir::new();
    let record = dir.0.join("args");
    let helper = dir.script(
        "helper",
        &format!("printf '%s\\n' \"$@\" > '{}'", record.display()),
    );
    let backend = VzBackend::new(helper, "cp".into());
    let disks = [disk("/d/root.raw", false)];
    let mut machine = backend
        .launch(
            &spec("console=hvc0", &disks),
            Path::new("/run/control.sock"),
        )
        .unwrap();
    assert!(wait_exit(machine.as_mut()).success());
    let recorded = fs::read_to_string(record).unwrap();
    assert_eq!(
        recorded.lines().collect::<Vec<_>>(),
        helper_args_for_strings(&spec("console=hvc0", &disks))
    );
}

fn helper_args_for_strings(spec: &MachineSpec<'_>) -> Vec<String> {
    strings(&helper_args_for(spec))
}

#[test]
fn a_helper_that_fails_before_ready_reports_its_status_and_stderr() {
    let dir = Dir::new();
    let helper = dir.script("helper", "echo 'framework refused to start' >&2\nexit 3");
    let backend = VzBackend::new(helper, "cp".into());
    let mut machine = backend.launch(&spec("c", &[]), Path::new("/s")).unwrap();
    let status = wait_exit(machine.as_mut());
    assert_eq!(status.code(), Some(3));
    assert_eq!(machine.diagnostics(true), "framework refused to start");
    assert!(!machine.guest_network_failed());
}

#[test]
fn a_helper_that_exits_zero_is_a_machine_that_stopped_itself() {
    let dir = Dir::new();
    let backend = VzBackend::new(dir.script("helper", "exit 0"), "cp".into());
    let mut machine = backend.launch(&spec("c", &[]), Path::new("/s")).unwrap();
    assert!(wait_exit(machine.as_mut()).success());
    assert_eq!(machine.diagnostics(true), "");
}

#[test]
fn terminating_the_machine_stops_the_helper() {
    use std::os::unix::process::ExitStatusExt;
    let dir = Dir::new();
    let backend = VzBackend::new(dir.script("helper", "exec sleep 60"), "cp".into());
    let mut machine = backend.launch(&spec("c", &[]), Path::new("/s")).unwrap();
    assert!(machine.exited().unwrap().is_none());
    machine.terminate().unwrap();
    // `exited` reaps the child, so a status means the process is gone.
    assert_eq!(wait_exit(machine.as_mut()).signal(), Some(9));
}

#[test]
fn a_missing_helper_names_it() {
    let backend = VzBackend::new("/nonexistent/helper".into(), "cp".into());
    let error = backend
        .launch(&spec("c", &[]), Path::new("/s"))
        .unwrap_err();
    assert!(error.to_string().contains("/nonexistent/helper"));
}

fn tool_args(command: &Command) -> Vec<String> {
    command
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn clones_run_the_tool_as_clone_dash_dash_source_destination() {
    let command = disks::clone_command(Path::new("cp"), Path::new("/b"), Path::new("/o"));
    assert_eq!(command.get_program(), "cp");
    assert_eq!(tool_args(&command), ["-c", "--", "/b", "/o"]);
}

const COPY: &str = "cp \"$3\" \"$4\"";
const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn overlays_are_independent_clones_and_the_base_is_untouched() {
    let dir = Dir::new();
    let tool = dir.script("clone", COPY);
    let backend = VzBackend::new("helper".into(), tool);
    let base = dir.0.join("base.raw");
    fs::write(&base, b"base").unwrap();
    let (first, second) = (dir.0.join("first.raw"), dir.0.join("second.raw"));
    backend
        .disks()
        .create_overlay(&base, first.clone(), TIMEOUT)
        .unwrap();
    backend
        .disks()
        .create_overlay(&base, second.clone(), TIMEOUT)
        .unwrap();
    fs::write(&first, b"changed").unwrap();
    assert_eq!(fs::read(&second).unwrap(), b"base");
    assert_eq!(fs::read(&base).unwrap(), b"base");

    let standalone = dir.0.join("standalone.raw");
    backend
        .disks()
        .convert_overlay(&first, standalone.clone(), TIMEOUT)
        .unwrap();
    fs::remove_file(&first).unwrap();
    fs::remove_file(&base).unwrap();
    assert_eq!(fs::read(&standalone).unwrap(), b"changed");
}

#[test]
fn a_failed_clone_reports_the_tool_error_and_leaves_no_overlay() {
    let dir = Dir::new();
    // Leaves a partial file behind before failing, as a real tool might.
    let tool = dir.script(
        "clone",
        "printf partial > \"$4\"\necho 'clonefile failed: Operation not supported' >&2\nexit 1",
    );
    let backend = VzBackend::new("helper".into(), tool);
    let base = dir.0.join("base.raw");
    fs::write(&base, b"base").unwrap();
    let overlay = dir.0.join("overlay.raw");
    let error = backend
        .disks()
        .create_overlay(&base, overlay.clone(), TIMEOUT)
        .unwrap_err();
    assert_eq!(error.stage, "create overlay");
    assert_eq!(error.path, overlay);
    assert!(error.source.to_string().contains("Operation not supported"));
    assert!(error.child.is_none() && error.cleanup.is_none());
    assert!(!overlay.exists());
    assert_eq!(fs::read(&base).unwrap(), b"base");

    let error = backend
        .disks()
        .convert_overlay(&base, dir.0.join("out.raw"), TIMEOUT)
        .unwrap_err();
    assert_eq!(error.stage, "convert workspace disk");
    assert!(!dir.0.join("out.raw").exists());
}

#[test]
fn a_missing_or_irregular_base_fails_before_any_tool_runs() {
    let dir = Dir::new();
    let ran = dir.0.join("ran");
    let tool = dir.script("clone", &format!("touch '{}'", ran.display()));
    let backend = VzBackend::new("helper".into(), tool);
    for base in [dir.0.join("missing.raw"), dir.0.clone()] {
        let overlay = dir.0.join("overlay.raw");
        let error = backend
            .disks()
            .create_overlay(&base, overlay.clone(), TIMEOUT)
            .unwrap_err();
        assert_eq!(error.stage, "check disk to clone");
        assert_eq!(error.path, base);
        assert!(!overlay.exists() && !ran.exists());
    }
}

#[test]
fn a_clone_that_exceeds_its_deadline_is_stopped_and_reported() {
    let dir = Dir::new();
    let tool = dir.script("clone", "exec sleep 60");
    let backend = VzBackend::new("helper".into(), tool);
    let base = dir.0.join("base.raw");
    fs::write(&base, b"base").unwrap();
    let error = backend
        .disks()
        .create_overlay(&base, dir.0.join("overlay.raw"), Duration::from_millis(200))
        .unwrap_err();
    assert_eq!(error.source.kind(), io::ErrorKind::TimedOut);
    assert!(
        error
            .source
            .to_string()
            .contains("cp exceeded its deadline")
    );
    assert!(error.child.is_none());
}
