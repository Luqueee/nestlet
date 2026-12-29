use super::*;
use crate::{Boot, BootKind, DirectBoot, DiskAttach, DiskRole, MacOsBoot, MachineResources};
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
            // Not `sh`: dash refuses `>&$fd` from descriptor 10 on, which parallel tests reach.
            .arg(format!("#!/bin/bash\n{body}\n"))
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
        boot: Boot::Direct(DirectBoot {
            kernel: Path::new("/k/Image"),
            initramfs: Path::new("/k/initramfs"),
            firmware: None,
            cmdline,
        }),
        disks,
        network: None,
        filesystems: &[],
        restore: false,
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
fn vz_declares_linux_aarch64_a_hypervisor_console_and_a_network_only_with_its_helper() {
    let backend = VzBackend::new("helper".into());
    let caps = backend.capabilities();
    assert_eq!(caps.platforms, &[Platform::LINUX_AARCH64]);
    assert_eq!(caps.console, Some("hvc0"));
    assert_eq!(caps.boots, &[BootKind::Direct]);
    assert!(caps.user_network.is_none());
    assert_eq!(backend.name(), "vz");
    assert_eq!(backend.disks().overlay_format(), DiskFormat::Raw);

    let backend = backend.with_nestlet_net("nestlet-net".into());
    let network = backend.capabilities().user_network.unwrap();
    assert_eq!(network.dns, std::net::Ipv4Addr::new(10, 0, 2, 2));
    assert!(network.host_forwards);
    assert!(!backend.capabilities().bridge_network);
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
    argv::helper_args(spec, &Control::Socket(Path::new("/run/control.sock")), None).unwrap()
}

#[test]
fn inherited_descriptors_replace_the_socket_path_and_add_the_network_card() {
    let (stream, _peer) = LocalStream::pair().unwrap();
    let fd = stream.as_raw_fd().to_string();
    let args = argv::helper_args(&spec("c", &[]), &Control::Connected(stream), Some(9)).unwrap();
    let args = strings(&args);
    assert_eq!(
        args[args.len() - 6..],
        [
            "--control-fd",
            &fd,
            "--network-fd",
            "9",
            "--network-mac",
            "52:54:00:12:34:56",
        ]
    );
    assert!(!args.iter().any(|arg| arg == "--control-socket"));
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
fn paths_pass_through_exactly_and_a_machine_without_network_has_no_network_flag() {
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
    let socket = Control::Socket(Path::new("/s"));
    let error = argv::helper_args(&spec("c", &ambiguous), &socket, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    // A read-only disk with that name is unambiguous: one suffix is stripped.
    let read_only = [disk("/d/x,ro", true)];
    let args = helper_args_for(&spec("c", &read_only));
    assert!(args.iter().any(|a| a == "/d/x,ro,ro"));

    let qcow2 = [DiskAttach {
        format: DiskFormat::Qcow2,
        ..disk("/d/x.qcow2", false)
    }];
    let error = argv::helper_args(&spec("c", &qcow2), &socket, None).unwrap_err();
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
    let backend = VzBackend::new(helper);
    let disks = [disk("/d/root.raw", false)];
    let mut machine = backend
        .launch(
            &spec("console=hvc0", &disks),
            Path::new("/run/control.sock"),
            Duration::from_secs(10),
        )
        .unwrap();
    assert!(wait_exit(machine.as_mut()).success());
    let recorded = fs::read_to_string(record).unwrap();
    assert_eq!(
        recorded.lines().collect::<Vec<_>>(),
        helper_args_for_strings(&spec("console=hvc0", &disks))
    );
}

/// The value that follows `flag` in the arguments of a script.
const VALUE_OF: &str = r#"value_of() {
    wanted=$1; shift
    while [ $# -gt 0 ]; do [ "$1" = "$wanted" ] && { echo "$2"; return; }; shift; done
}
"#;

#[test]
fn a_connected_control_stream_reaches_the_helper_and_closes_with_it() {
    use std::io::Read;
    let dir = Dir::new();
    let helper = dir.script(
        "helper",
        &format!("{VALUE_OF}fd=$(value_of --control-fd \"$@\"); echo hello >&$fd"),
    );
    let backend = VzBackend::new(helper);
    let (mut host, child) = LocalStream::pair().unwrap();
    host.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut machine = backend
        .launch_connected(&spec("c", &[]), &dir.0, child, TIMEOUT)
        .unwrap();
    // The end of the stream arrives only if this process kept no copy of the helper's end.
    let mut received = String::new();
    host.read_to_string(&mut received).unwrap();
    assert_eq!(received, "hello\n");
    assert!(wait_exit(machine.as_mut()).success());
}

#[test]
fn a_helper_sees_the_end_of_its_input_when_the_machine_is_dropped() {
    let dir = Dir::new();
    let ended = dir.0.join("ended");
    let helper = dir.script(
        "helper",
        &format!("cat > /dev/null; echo > '{}'", ended.display()),
    );
    let backend = VzBackend::new(helper);
    let machine = backend
        .launch(&spec("c", &[]), Path::new("/s"), TIMEOUT)
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(!ended.exists(), "the input closed while the machine ran");
    drop(machine);
    let deadline = Instant::now() + TIMEOUT;
    while !ended.exists() {
        assert!(Instant::now() < deadline, "the helper never saw the end");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_network_starts_its_helper_first_and_joins_both_with_one_socket() {
    let dir = Dir::new();
    let config = dir.0.join("config");
    // Sends a frame on its end, then serves until its input closes.
    let net = dir.script(
        "net",
        &format!(
            "read -r config; echo \"$config\" > '{}'\nfd=${{config#*\\\"datagram_fd\\\":}}; fd=${{fd%%[,\\}}]*}}\nprintf frame >&$fd; echo ready; cat > /dev/null",
            config.display()
        ),
    );
    let frame = dir.0.join("frame");
    let helper = dir.script(
        "helper",
        &format!(
            "{VALUE_OF}fd=$(value_of --network-fd \"$@\"); dd bs=100 count=1 <&$fd > '{}' 2> /dev/null",
            frame.display()
        ),
    );
    let backend = VzBackend::new(helper).with_nestlet_net(net);
    let network = crate::NetworkConfig {
        forwards: vec![crate::TcpForward {
            host: "127.0.0.1:8080".parse().unwrap(),
            guest: "10.0.2.15:80".parse().unwrap(),
        }],
        ..Default::default()
    };
    let mut with = spec("c", &[]);
    with.network = Some(&network);
    let mut machine = backend.launch(&with, Path::new("/s"), TIMEOUT).unwrap();
    assert!(wait_exit(machine.as_mut()).success());
    assert_eq!(fs::read(&frame).unwrap(), b"frame");
    let config: serde_json::Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    assert_eq!(config["guest"], "10.0.2.15/24");
    assert_eq!(config["gateway"], "10.0.2.2");
    assert_eq!(config["forwards"][0]["guest"], 80);
    assert!(config.get("qemu_socket").is_none());
}

#[test]
fn a_network_helper_that_fails_stops_the_launch_and_says_why() {
    let dir = Dir::new();
    let ran = dir.0.join("ran");
    let helper = dir.script("helper", &format!("touch '{}'", ran.display()));
    let net = dir.script("net", "echo 'port 8080 is taken' >&2; exit 1");
    let backend = VzBackend::new(helper).with_nestlet_net(net);
    let network = crate::NetworkConfig::default();
    let mut with = spec("c", &[]);
    with.network = Some(&network);
    let error = backend.launch(&with, Path::new("/s"), TIMEOUT).unwrap_err();
    assert!(error.to_string().contains("port 8080 is taken"), "{error}");
    assert!(!ran.exists(), "the helper was started");
}

#[test]
fn a_guest_that_cannot_set_up_its_network_is_seen_past_a_long_boot_console() {
    let dir = Dir::new();
    let helper = dir.script(
        "helper",
        "head -c 20000 /dev/zero | tr '\\0' x >&2; echo 'NESTLET_NETWORK_SETUP_FAILED!' >&2",
    );
    let mut machine = VzBackend::new(helper)
        .launch(&spec("c", &[]), Path::new("/s"), TIMEOUT)
        .unwrap();
    wait_exit(machine.as_mut());
    machine.diagnostics(true);
    assert!(machine.guest_network_failed());
}

#[test]
fn directory_mounts_are_refused_before_the_helper_runs() {
    let dir = Dir::new();
    let record = dir.0.join("ran");
    let helper = dir.script("helper", &format!("touch '{}'", record.display()));
    let backend = VzBackend::new(helper);
    let disks = [disk("/d/root.raw", false)];
    let filesystems = [crate::FilesystemAttach {
        socket: "/run/fs.sock".into(),
        tag: "data".into(),
    }];
    let mut with = spec("console=hvc0", &disks);
    with.filesystems = &filesystems;
    let error = backend
        .launch(
            &with,
            Path::new("/run/control.sock"),
            Duration::from_secs(10),
        )
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("directory mounts"), "{error}");
    assert!(!record.exists(), "the helper was started");
}

fn helper_args_for_strings(spec: &MachineSpec<'_>) -> Vec<String> {
    strings(&helper_args_for(spec))
}

#[test]
fn a_helper_that_fails_before_ready_reports_its_status_and_stderr() {
    let dir = Dir::new();
    let helper = dir.script("helper", "echo 'framework refused to start' >&2\nexit 3");
    let backend = VzBackend::new(helper);
    let mut machine = backend
        .launch(&spec("c", &[]), Path::new("/s"), Duration::from_secs(10))
        .unwrap();
    let status = wait_exit(machine.as_mut());
    assert_eq!(status.code(), Some(3));
    assert_eq!(machine.diagnostics(true), "framework refused to start");
    assert!(!machine.guest_network_failed());
}

#[test]
fn a_helper_that_exits_zero_is_a_machine_that_stopped_itself() {
    let dir = Dir::new();
    let backend = VzBackend::new(dir.script("helper", "exit 0"));
    let mut machine = backend
        .launch(&spec("c", &[]), Path::new("/s"), Duration::from_secs(10))
        .unwrap();
    assert!(wait_exit(machine.as_mut()).success());
    assert_eq!(machine.diagnostics(true), "");
}

#[test]
fn terminating_the_machine_stops_the_helper() {
    use std::os::unix::process::ExitStatusExt;
    let dir = Dir::new();
    let backend = VzBackend::new(dir.script("helper", "exec sleep 60"));
    let mut machine = backend
        .launch(&spec("c", &[]), Path::new("/s"), Duration::from_secs(10))
        .unwrap();
    assert!(machine.exited().unwrap().is_none());
    machine.terminate().unwrap();
    // `exited` reaps the child, so a status means the process is gone.
    assert_eq!(wait_exit(machine.as_mut()).signal(), Some(9));
}

#[test]
fn a_missing_helper_names_it() {
    let backend = VzBackend::new("/nonexistent/helper".into());
    let error = backend
        .launch(&spec("c", &[]), Path::new("/s"), Duration::from_secs(10))
        .unwrap_err();
    assert!(error.to_string().contains("/nonexistent/helper"));
}

/// Stands in for `clonefile(2)` where it does not exist: a copy, which is independent too.
fn copy_clone(source: &Path, destination: &Path) -> io::Result<()> {
    fs::copy(source, destination).map(drop)
}

fn refusing_clone(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "volume does not support cloning",
    ))
}

fn unreachable_clone(_: &Path, _: &Path) -> io::Result<()> {
    panic!("the cloner must not run");
}

const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn overlays_are_independent_clones_and_the_base_is_untouched() {
    let dir = Dir::new();
    let backend = VzBackend::with_cloner("helper".into(), copy_clone);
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
fn a_clone_of_a_read_only_base_is_writable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new();
    let backend = VzBackend::with_cloner("helper".into(), copy_clone);
    let base = dir.0.join("base.raw");
    fs::write(&base, b"cached").unwrap();
    fs::set_permissions(&base, fs::Permissions::from_mode(0o444)).unwrap();
    let overlay = dir.0.join("overlay.raw");
    backend
        .disks()
        .create_overlay(&base, overlay.clone(), TIMEOUT)
        .unwrap();
    assert_eq!(
        overlay.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::write(&overlay, b"written").unwrap();
    assert_eq!(fs::read(&base).unwrap(), b"cached");
    assert_eq!(base.metadata().unwrap().permissions().mode() & 0o777, 0o444);
}

#[test]
fn a_clone_the_volume_refuses_is_an_error_not_a_copy() {
    let dir = Dir::new();
    let backend = VzBackend::with_cloner("helper".into(), refusing_clone);
    let base = dir.0.join("base.raw");
    fs::write(&base, b"base").unwrap();
    let overlay = dir.0.join("overlay.raw");
    let error = backend
        .disks()
        .create_overlay(&base, overlay.clone(), TIMEOUT)
        .unwrap_err();
    assert_eq!(error.stage, "create overlay");
    assert_eq!(error.path, overlay);
    assert_eq!(error.source.kind(), io::ErrorKind::Unsupported);
    assert!(error.child.is_none() && error.cleanup.is_none());
    assert!(!overlay.exists());
    assert_eq!(fs::read(&base).unwrap(), b"base");

    let output = dir.0.join("out.raw");
    let error = backend
        .disks()
        .convert_overlay(&base, output.clone(), TIMEOUT)
        .unwrap_err();
    assert_eq!(error.stage, "convert workspace disk");
    assert!(!output.exists());
}

#[test]
fn a_missing_or_irregular_base_fails_before_any_clone() {
    let dir = Dir::new();
    let backend = VzBackend::with_cloner("helper".into(), unreachable_clone);
    for base in [dir.0.join("missing.raw"), dir.0.clone()] {
        let overlay = dir.0.join("overlay.raw");
        let error = backend
            .disks()
            .create_overlay(&base, overlay.clone(), TIMEOUT)
            .unwrap_err();
        assert_eq!(error.stage, "check disk to clone");
        assert_eq!(error.path, base);
        assert!(!overlay.exists());
    }
}

/// Without clonefile(2) the real backend refuses rather than copying.
#[cfg(not(target_os = "macos"))]
#[test]
fn off_macos_the_real_backend_cannot_clone() {
    let dir = Dir::new();
    let backend = VzBackend::new("helper".into());
    let base = dir.0.join("base.raw");
    fs::write(&base, b"base").unwrap();
    let overlay = dir.0.join("overlay.raw");
    let error = backend
        .disks()
        .create_overlay(&base, overlay.clone(), TIMEOUT)
        .unwrap_err();
    assert_eq!(error.source.kind(), io::ErrorKind::Unsupported);
    assert!(!overlay.exists());
}

/// Real APFS clones, where `clonefile(2)` exists.
#[cfg(target_os = "macos")]
#[test]
fn on_macos_clonefile_makes_independent_clones_and_never_overwrites() {
    let dir = Dir::new();
    let backend = VzBackend::new("helper".into());
    let base = dir.0.join("base.raw");
    fs::write(&base, vec![7u8; 1 << 20]).unwrap();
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
    assert_eq!(fs::read(&second).unwrap(), vec![7u8; 1 << 20]);
    assert_eq!(fs::read(&base).unwrap(), vec![7u8; 1 << 20]);
    let error = backend
        .disks()
        .create_overlay(&base, first.clone(), TIMEOUT)
        .unwrap_err();
    assert_eq!(error.source.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&first).unwrap(), b"changed");
    let standalone = dir.0.join("standalone.raw");
    backend
        .disks()
        .convert_overlay(&first, standalone.clone(), TIMEOUT)
        .unwrap();
    fs::remove_file(&first).unwrap();
    fs::remove_file(&base).unwrap();
    assert_eq!(fs::read(&standalone).unwrap(), b"changed");
}

fn macos_spec<'a>(disks: &'a [DiskAttach<'a>]) -> MachineSpec<'a> {
    let mut machine = spec("", disks);
    machine.platform = Platform::MACOS_AARCH64;
    machine.boot = Boot::MacOs(MacOsBoot {
        hardware_model: Path::new("/b/hardware-model.bin"),
        auxiliary_storage: Path::new("/i/auxiliary.bin"),
        machine_identifier: Path::new("/i/machine-id.bin"),
    });
    machine
}

#[test]
fn a_boot_kind_the_guest_does_not_use_is_refused_before_any_process_starts() {
    let disks = [disk("/d/root.raw", false)];
    let socket = Path::new("/run/control.sock");
    let linux = VzBackend::new("/nonexistent/helper".into());
    let error = linux
        .launch(&macos_spec(&disks), socket, Duration::from_secs(10))
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("macOS bundle boot"), "{error}");

    let macos = VzBackend::macos("/nonexistent/helper".into(), "/bundle".into());
    let error = macos
        .launch(
            &spec("console=hvc0", &disks),
            socket,
            Duration::from_secs(10),
        )
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("direct Linux boot"), "{error}");
}

#[test]
fn the_macos_guest_declares_its_platform_boot_and_no_console_or_network() {
    let backend = VzBackend::macos("helper".into(), "/bundle".into());
    let caps = backend.capabilities();
    assert_eq!(caps.platforms, &[Platform::MACOS_AARCH64]);
    assert_eq!(caps.boots, &[BootKind::MacOs]);
    assert!(caps.console.is_none() && caps.user_network.is_none());
    assert_eq!(backend.macos_bundle(), Some(Path::new("/bundle")));
    assert!(VzBackend::new("helper".into()).macos_bundle().is_none());
    assert_eq!(backend.disks().overlay_format(), DiskFormat::Raw);
}

#[test]
fn macos_helper_args_carry_the_platform_files_the_port_and_the_disks() {
    let disks = [disk("/i/disk.img", false)];
    assert_eq!(
        helper_args_for_strings(&macos_spec(&disks)),
        [
            "--boot",
            "macos",
            "--hardware-model",
            "/b/hardware-model.bin",
            "--auxiliary-storage",
            "/i/auxiliary.bin",
            "--machine-identifier",
            "/i/machine-id.bin",
            "--vsock-port",
            "1024",
            "--cpus",
            "2",
            "--memory-mib",
            "512",
            "--disk",
            "/i/disk.img",
            "--control-socket",
            "/run/control.sock",
        ]
    );
}

fn sealed_bundle(dir: &Dir) -> crate::macos_bundle::Bundle {
    use crate::macos_bundle::*;
    let bundle = dir.0.join("bundle");
    fs::create_dir(&bundle).unwrap();
    fs::write(bundle.join(DISK_FILE), vec![1u8; 1024]).unwrap();
    fs::write(bundle.join(AUXILIARY_STORAGE_FILE), b"aux").unwrap();
    fs::write(bundle.join(HARDWARE_MODEL_FILE), b"hw").unwrap();
    let digest = |name: &str| {
        use sha2::{Digest, Sha256};
        Sha256::digest(fs::read(bundle.join(name)).unwrap())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    fs::write(
        bundle.join(MANIFEST_FILE),
        serde_json::json!({
            "version": 1,
            "files": {
                DISK_FILE: digest(DISK_FILE),
                AUXILIARY_STORAGE_FILE: digest(AUXILIARY_STORAGE_FILE),
                HARDWARE_MODEL_FILE: digest(HARDWARE_MODEL_FILE),
            },
        })
        .to_string(),
    )
    .unwrap();
    verify(&bundle).unwrap()
}

#[test]
fn instances_of_one_bundle_are_independent_and_the_bundle_is_untouched() {
    let dir = Dir::new();
    let bundle = sealed_bundle(&dir);
    for name in ["disk.img", "auxiliary.bin"] {
        fs::set_permissions(
            bundle.directory().join(name),
            fs::Permissions::from_mode(0o444),
        )
        .unwrap();
    }
    let backend = VzBackend::with_cloner("helper".into(), copy_clone);
    let (first, second) = (dir.0.join("first"), dir.0.join("second"));
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let a = backend.prepare_macos_instance(&bundle, &first).unwrap();
    let b = backend.prepare_macos_instance(&bundle, &second).unwrap();
    assert_ne!(a.machine_identifier, b.machine_identifier);
    assert!(!a.machine_identifier.exists());
    fs::write(&a.disk, b"changed").unwrap();
    fs::write(&a.auxiliary_storage, b"changed").unwrap();
    assert_eq!(fs::read(&b.disk).unwrap(), vec![1u8; 1024]);
    assert_eq!(fs::read(&b.auxiliary_storage).unwrap(), b"aux");
    crate::macos_bundle::verify(bundle.directory()).unwrap();
    for path in [&a.disk, &a.auxiliary_storage] {
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn a_failed_macos_clone_leaves_no_file_and_never_replaces_one() {
    let dir = Dir::new();
    let bundle = sealed_bundle(&dir);
    let target = dir.0.join("instance");
    fs::create_dir(&target).unwrap();

    let refusing = VzBackend::with_cloner("helper".into(), refusing_clone);
    let error = refusing
        .prepare_macos_instance(&bundle, &target)
        .unwrap_err();
    assert_eq!(error.source.kind(), io::ErrorKind::Unsupported);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

    // The disk clone fails after the auxiliary clone succeeded: the auxiliary clone is removed.
    fn disk_refusing(source: &Path, destination: &Path) -> io::Result<()> {
        if source.ends_with("disk.img") {
            return refusing_clone(source, destination);
        }
        copy_clone(source, destination)
    }
    let backend = VzBackend::with_cloner("helper".into(), disk_refusing);
    let error = backend
        .prepare_macos_instance(&bundle, &target)
        .unwrap_err();
    assert!(error.cleanup.is_none());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

    // Like clonefile(2), refuse to replace an existing file.
    fn exclusive_clone(source: &Path, destination: &Path) -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        io::copy(&mut fs::File::open(source)?, &mut file).map(drop)
    }
    let backend = VzBackend::with_cloner("helper".into(), exclusive_clone);
    fs::write(target.join("disk.img"), b"mine").unwrap();
    backend
        .prepare_macos_instance(&bundle, &target)
        .unwrap_err();
    assert_eq!(fs::read(target.join("disk.img")).unwrap(), b"mine");
}

#[cfg(target_os = "macos")]
#[test]
fn real_clones_of_a_bundle_diverge_and_never_replace_a_file() {
    let dir = Dir::new();
    let bundle = sealed_bundle(&dir);
    let backend = VzBackend::macos("helper".into(), bundle.directory().into());
    let (first, second) = (dir.0.join("first"), dir.0.join("second"));
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let a = backend.prepare_macos_instance(&bundle, &first).unwrap();
    let b = backend.prepare_macos_instance(&bundle, &second).unwrap();
    fs::write(&a.disk, b"changed").unwrap();
    assert_eq!(fs::read(&b.disk).unwrap(), vec![1u8; 1024]);
    crate::macos_bundle::verify(bundle.directory()).unwrap();
    // The second preparation into the same directory finds files already there.
    backend.prepare_macos_instance(&bundle, &first).unwrap_err();
    assert_eq!(fs::read(&a.disk).unwrap(), b"changed");
}
