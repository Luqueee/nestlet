use super::{NetworkConfig, TcpForward, Workspace, WorkspaceConfig};
use std::fs;
#[cfg(target_os = "linux")]
use std::io::Read;
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(crate) struct AlternateBackend {
    disks: crate::QemuBackend,
    fail_launch: bool,
    pub(crate) platforms: &'static [crate::Platform],
    pub(crate) boots: &'static [crate::BootKind],
    launch_directory: std::sync::Mutex<Option<PathBuf>>,
    launch_cmdline: std::sync::Mutex<Option<String>>,
}

impl AlternateBackend {
    pub(crate) fn new(disks: crate::QemuBackend, fail_launch: bool) -> Self {
        Self {
            disks,
            fail_launch,
            platforms: &[crate::Platform::LINUX_AARCH64],
            boots: &[crate::BootKind::Direct],
            launch_directory: std::sync::Mutex::new(None),
            launch_cmdline: std::sync::Mutex::new(None),
        }
    }
}

impl crate::Backend for AlternateBackend {
    fn name(&self) -> &str {
        "alternate"
    }

    fn capabilities(&self) -> crate::Capabilities<'_> {
        crate::Capabilities {
            platforms: self.platforms,
            boots: self.boots,
            console: Some("hvc0"),
            bridge_network: true,
            user_network: Some(crate::UserNetwork {
                dns: "192.0.2.53".parse().unwrap(),
                host_forwards: false,
            }),
        }
    }

    fn disks(&self) -> &dyn crate::DiskStore {
        &self.disks
    }

    fn launch(
        &self,
        spec: &crate::MachineSpec<'_>,
        socket: &std::path::Path,
        _timeout: std::time::Duration,
    ) -> std::io::Result<Box<dyn crate::Machine>> {
        *self.launch_cmdline.lock().unwrap() =
            Some(spec.boot.direct("alternate")?.cmdline.to_owned());
        *self.launch_directory.lock().unwrap() = socket.parent().map(std::path::Path::to_owned);
        if self.fail_launch {
            return Err(std::io::Error::other("deliberate launch failure"));
        }
        Ok(Box::new(ExitedMachine(
            std::process::Command::new("false").spawn()?,
        )))
    }
}

#[derive(Debug)]
struct ExitedMachine(std::process::Child);

impl crate::Machine for ExitedMachine {
    fn exited(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.0.try_wait()
    }
    fn terminate(&mut self) -> std::io::Result<()> {
        self.0.kill()
    }
    fn diagnostics(&self, _: bool) -> String {
        "deliberate diagnostic".into()
    }
    fn guest_network_failed(&self) -> bool {
        false
    }
}

fn alternate(fixture: &Fixture, fail_launch: bool) -> std::sync::Arc<AlternateBackend> {
    std::sync::Arc::new(AlternateBackend::new(
        crate::QemuBackend::new(fixture.0.join("qemu"), fixture.0.join("img")),
        fail_launch,
    ))
}

#[test]
fn alternate_backend_rejects_unsupported_inputs_before_preparation() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    config.backend = alternate(&fixture, false);
    config.base_image = fixture.0.join("missing");
    let error = Workspace::start(config).unwrap_err();
    assert!(error.cause.contains("alternate") && error.cause.contains("linux/x86_64"));
    assert!(error.preparation.is_none() && error.pending.is_none());

    for (cpus, memory_mib) in [(0, 256), (1, 0)] {
        let mut config = fixture.config();
        config.backend = alternate(&fixture, false);
        config.platform = crate::Platform::LINUX_AARCH64;
        config.resources = crate::MachineResources { cpus, memory_mib };
        config.base_image = fixture.0.join("missing");
        let error = Workspace::start(config).unwrap_err();
        assert!(error.cause.contains("resources"));
        assert!(error.preparation.is_none() && error.pending.is_none());
    }

    let mut config = fixture.config();
    config.backend = alternate(&fixture, false);
    config.platform = crate::Platform::LINUX_AARCH64;
    config.base_image = fixture.0.join("missing");
    config.network = Some(NetworkConfig {
        forwards: vec![TcpForward {
            host: "127.0.0.1:1234".parse().unwrap(),
            guest: "192.0.2.10:80".parse().unwrap(),
        }],
        ..Default::default()
    });
    let error = Workspace::start(config).unwrap_err();
    assert!(error.cause.contains("alternate") && error.cause.contains("forwards"));
    assert!(error.preparation.is_none() && error.pending.is_none());
}

#[test]
fn a_boot_kind_the_backend_does_not_declare_is_refused_before_preparation() {
    let fixture = Fixture::new("ready");
    for (boots, expected) in [
        (
            &[crate::BootKind::Direct][..],
            "does not support macOS bundle boot",
        ),
        (
            &[crate::BootKind::Direct, crate::BootKind::MacOs][..],
            "only through Workspace::start_macos",
        ),
    ] {
        let mut backend = AlternateBackend::new(
            crate::QemuBackend::new(fixture.0.join("qemu"), fixture.0.join("img")),
            false,
        );
        backend.platforms = &[crate::Platform::MACOS_AARCH64];
        backend.boots = boots;
        let backend = std::sync::Arc::new(backend);
        let mut config = fixture.config();
        config.backend = backend.clone();
        config.platform = crate::Platform::MACOS_AARCH64;
        config.base_image = fixture.0.join("missing");
        let error = Workspace::start(config).unwrap_err();
        assert!(
            error.cause.contains("alternate") && error.cause.contains(expected),
            "{}",
            error.cause
        );
        assert!(error.preparation.is_none() && error.pending.is_none());
        assert!(backend.launch_directory.lock().unwrap().is_none());
    }
}

#[test]
fn a_direct_boot_backend_without_a_console_is_refused_before_preparation() {
    #[derive(Debug)]
    struct NoConsole(AlternateBackend);
    impl crate::Backend for NoConsole {
        fn name(&self) -> &str {
            "no-console"
        }
        fn capabilities(&self) -> crate::Capabilities<'_> {
            crate::Capabilities {
                console: None,
                ..self.0.capabilities()
            }
        }
        fn disks(&self) -> &dyn crate::DiskStore {
            self.0.disks()
        }
        fn launch(
            &self,
            spec: &crate::MachineSpec<'_>,
            socket: &std::path::Path,
            timeout: std::time::Duration,
        ) -> std::io::Result<Box<dyn crate::Machine>> {
            self.0.launch(spec, socket, timeout)
        }
    }
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    config.backend = std::sync::Arc::new(NoConsole(AlternateBackend::new(
        crate::QemuBackend::new(fixture.0.join("qemu"), fixture.0.join("img")),
        false,
    )));
    config.platform = crate::Platform::LINUX_AARCH64;
    config.base_image = fixture.0.join("missing");
    let error = Workspace::start(config).unwrap_err();
    assert!(
        error.cause.contains("declares no console"),
        "{}",
        error.cause
    );
    assert!(error.preparation.is_none() && error.pending.is_none());
}

#[test]
fn alternate_backend_launch_and_early_exit_are_failures() {
    let fixture = Fixture::new("ready");
    for fail_launch in [true, false] {
        let mut config = fixture.config();
        let backend = alternate(&fixture, fail_launch);
        config.backend = backend.clone();
        config.platform = crate::Platform::LINUX_AARCH64;
        let error = Workspace::start(config).unwrap_err();
        assert!(error.cause.contains("alternate"));
        assert!(
            error
                .cause
                .contains(if fail_launch { "launch" } else { "readiness" })
        );
        if !fail_launch {
            assert!(
                error
                    .cause
                    .contains("alternate stderr: deliberate diagnostic")
            );
        }
        assert!(error.cleanup.is_none() && error.pending.is_none() && error.preparation.is_none());
        assert_eq!(
            backend.launch_cmdline.lock().unwrap().as_deref(),
            Some("console=hvc0 quiet panic=-1")
        );
        assert!(
            !backend
                .launch_directory
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .exists()
        );
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new(mode: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nestlet-lifecycle-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("base"), b"base").unwrap();
        super::test_support::write_executable(
            &dir.join("img"),
            "#!/bin/sh\nprintf overlay > \"$8\"\n",
        );
        let executable = std::env::current_exe().unwrap();
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nwhile [ $# -gt 0 ]; do\n if [ \"$1\" = '-chardev' ]; then shift; socket=${{1#*path=}}; fi\n shift\ndone\nexport NESTLET_CHILD_MODE='{mode}' NESTLET_CHILD_SOCKET=\"$socket\"\nexec '{}' --exact lifecycle_tests::controlled_child --nocapture\n",
            dir.join("args").display(),
            executable.display()
        );
        super::test_support::write_executable(&dir.join("qemu"), &script);
        // A passt stand-in: serves its socket and, in `forward` mode, the host side of its rules.
        let passt = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nwhile [ $# -gt 0 ]; do\n if [ \"$1\" = '--socket' ]; then shift; socket=$1; fi\n if [ \"$1\" = '--pid' ]; then shift; pidfile=$1; fi\n if [ \"$1\" = '--tcp-ports' ]; then shift; case $1 in */*) rest=${{1#*/}}; host=${{1%%/*}}:${{rest%%:*}};; esac; fi\n shift\ndone\nexport NESTLET_CHILD_MODE='{mode}' NESTLET_CHILD_SOCKET=\"$socket\" NESTLET_CHILD_PID=\"$pidfile\" NESTLET_CHILD_FORWARD=\"$host\" NESTLET_FORWARD_DIR='{}'\nexec '{}' --exact lifecycle_tests::controlled_passt --nocapture\n",
            dir.join("passt-args").display(),
            dir.display(),
            executable.display()
        );
        super::test_support::write_executable(&dir.join("passt"), &passt);
        Self(dir)
    }
    fn backend(&self, qemu_img: &std::path::Path) -> std::sync::Arc<crate::QemuBackend> {
        let backend = crate::QemuBackend::new(self.0.join("qemu"), qemu_img.to_owned());
        #[cfg(target_os = "linux")]
        let backend = backend.with_passt(self.0.join("passt"));
        std::sync::Arc::new(backend)
    }
    fn config(&self) -> WorkspaceConfig {
        WorkspaceConfig {
            filesystems: Vec::new(),
            run_root: None,
            backend: self.backend(&self.0.join("img")),
            platform: crate::Platform::LINUX_X86_64,
            resources: crate::MachineResources::default(),
            kernel: self.0.join("kernel"),
            initramfs: self.0.join("initramfs"),
            firmware: None,
            base_image: self.0.join("base"),
            network: None,
            proxy: None,
            startup_timeout: Duration::from_secs(2),
            shutdown_timeout: Duration::from_secs(2),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn controlled_child() {
    let Ok(mode) = std::env::var("NESTLET_CHILD_MODE") else {
        return;
    };
    if mode == "exit" {
        let mut stderr = std::io::stderr().lock();
        stderr.write_all(b"controlled QEMU failure\n").unwrap();
        for _ in 0..64 {
            stderr.write_all(&[b'x'; 4096]).unwrap();
        }
        std::process::exit(23);
    }
    if mode == "network_failure" {
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(b"guest secret must not escape\nNESTLET_NESTLET_NETWORK_")
            .unwrap();
        stdout.flush().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        stdout.write_all(b"SETUP_FAILED!").unwrap();
        stdout.flush().unwrap();
        loop {
            std::thread::park();
        }
    }
    let mut socket = UnixStream::connect(std::env::var("NESTLET_CHILD_SOCKET").unwrap()).unwrap();
    if mode == "invalid_cleanup" {
        let directory = PathBuf::from(std::env::var("NESTLET_CHILD_SOCKET").unwrap())
            .parent()
            .unwrap()
            .to_owned();
        fs::rename(&directory, directory.with_extension("moved")).unwrap();
        fs::write(&directory, b"blocker").unwrap();
        socket.write_all(b"INVALID\n").unwrap();
        loop {
            std::thread::park();
        }
    }
    match mode.as_str() {
        "ready" | "forward" => socket.write_all(b"NESTLET_READY_V1\n").unwrap(),
        "invalid" => socket.write_all(b"INVALID\n").unwrap(),
        "disconnect" => {
            drop(socket);
            loop {
                std::thread::park();
            }
        }
        "timeout" => (),
        _ => panic!("unknown mode"),
    }
    loop {
        std::thread::park();
    }
}

/// The passt stand-in: its socket exists while it runs, and in `forward` mode so does the
/// host side of its forward rule, which answers `owned`.
#[test]
fn controlled_passt() {
    let Ok(mode) = std::env::var("NESTLET_CHILD_MODE") else {
        return;
    };
    let _socket = UnixListener::bind(std::env::var("NESTLET_CHILD_SOCKET").unwrap()).unwrap();
    // Like passt, ready once the pid file says so.
    fs::write(
        std::env::var("NESTLET_CHILD_PID").unwrap(),
        format!("{}\n", std::process::id()),
    )
    .unwrap();
    if mode == "forward" {
        let path = PathBuf::from(std::env::var("NESTLET_FORWARD_DIR").unwrap())
            .join(std::env::var("NESTLET_CHILD_FORWARD").unwrap());
        for mut connection in UnixListener::bind(path).unwrap().incoming().flatten() {
            connection.write_all(b"owned").unwrap();
        }
    }
    loop {
        std::thread::park();
    }
}

#[test]
fn workspace_disk_is_private_attached_and_cleaned() {
    let fixture = Fixture::new("ready");
    let base = fixture.0.join("workspace-base");
    fs::write(&base, b"workspace base").unwrap();
    let mut first = Workspace::start_with_workspace_disk(fixture.config(), &base).unwrap();
    let first_dir = first.directory().to_owned();
    let first_overlay = first_dir.join("workspace.qcow2");
    let args = fs::read_to_string(fixture.0.join("args")).unwrap();
    assert!(args.contains(&format!(
        "file={},if=virtio,format=qcow2,werror=report",
        first_overlay.display()
    )));
    assert!(first_dir.join("overlay.qcow2").exists());

    let mut second = Workspace::start_with_workspace_disk(fixture.config(), &base).unwrap();
    let second_overlay = second.directory().join("workspace.qcow2");
    assert_ne!(first_overlay, second_overlay);
    fs::write(&first_overlay, b"first").unwrap();
    assert_eq!(fs::read(&second_overlay).unwrap(), b"overlay");
    first.stop().unwrap();
    assert!(!first_dir.exists());
    assert!(second_overlay.exists());
    assert_eq!(fs::read(&base).unwrap(), b"workspace base");
    second.stop().unwrap();
}

#[test]
fn start_workspace_stops_the_guest_when_control_cannot_be_negotiated() {
    // The fake guest reports readiness but never answers the control protocol.
    let fixture = Fixture::new("ready");
    let base = fixture.0.join("workspace-base");
    fs::write(&base, b"workspace base").unwrap();
    let mut config = fixture.config();
    config.startup_timeout = Duration::from_millis(500);
    let error = crate::host::start_workspace(config, &base).unwrap_err();
    assert!(error.cause.starts_with("enable guest control"), "{error}");
    // The guest was stopped and cleaned up: nothing is retained for a retry.
    assert!(error.cleanup.is_none() && error.pending.is_none());
}

#[test]
fn workspace_disk_export_retries_and_never_replaces_destination() {
    let fixture = Fixture::new("ready");
    let base = fixture.0.join("workspace-base");
    let destination = fixture.0.join("result");
    fs::write(&base, b"base").unwrap();
    fs::write(&destination, b"foreign").unwrap();
    super::test_support::write_executable(
        &fixture.0.join("img"),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = convert ]; then\n if [ ! -f '{}' ]; then printf partial > \"$7\"; echo failed >&2; exit 1; fi\n printf converted > \"$7\"\nelse printf overlay > \"$8\"; fi\n",
            fixture.0.join("permit").display()
        ),
    );
    let mut workspace = Workspace::start_with_workspace_disk(fixture.config(), &base).unwrap();
    let directory = workspace.directory().to_owned();
    assert!(
        workspace
            .finish_workspace_disk(&destination)
            .unwrap_err()
            .to_string()
            .contains("failed")
    );
    assert!(directory.exists());
    assert!(!workspace.is_running().unwrap());
    assert_eq!(fs::read(&destination).unwrap(), b"foreign");
    fs::write(fixture.0.join("permit"), b"yes").unwrap();
    assert_eq!(
        workspace
            .finish_workspace_disk(&destination)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&destination).unwrap(), b"foreign");
    fs::remove_file(&destination).unwrap();
    workspace.finish_workspace_disk(&destination).unwrap();
    assert_eq!(fs::read(&destination).unwrap(), b"converted");
    assert!(!directory.exists());
    assert_eq!(fs::read(&base).unwrap(), b"base");
}

#[test]
fn an_independent_workspace_disk_is_published_without_converting_it() {
    let fixture = Fixture::new("ready");
    super::test_support::write_executable(
        &fixture.0.join("img"),
        "#!/bin/sh\n[ \"$1\" = convert ] && exit 1\nprintf overlay > \"$8\"\n",
    );
    let base = fixture.0.join("workspace-base");
    let input = fixture.0.join("input");
    let destination = fixture.0.join("result");
    let mut header = [0u8; 104];
    header[..8].copy_from_slice(b"QFI\xfb\0\0\0\x03");
    fs::write(&base, header).unwrap();
    fs::write(&input, b"input").unwrap();
    let mut workspace =
        Workspace::start_inner(fixture.config(), Some(&base), Some(&input)).unwrap();
    let directory = workspace.directory().to_owned();
    fs::write(&destination, b"foreign").unwrap();
    assert_eq!(
        workspace
            .finish_workspace_disk(&destination)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&destination).unwrap(), b"foreign");
    fs::remove_file(&destination).unwrap();
    workspace.finish_workspace_disk(&destination).unwrap();
    assert_eq!(fs::read(&destination).unwrap(), header);
    assert_eq!(fs::read(&base).unwrap(), header);
    assert!(!directory.exists());
}

#[test]
fn workspace_disk_export_timeout_retains_resources_for_retry() {
    let fixture = Fixture::new("ready");
    let base = fixture.0.join("workspace-base");
    let destination = fixture.0.join("result");
    fs::write(&base, b"base").unwrap();
    super::test_support::write_executable(
        &fixture.0.join("img"),
        "#!/bin/sh\nif [ \"$1\" = convert ]; then exec sleep 10; fi\nprintf overlay > \"$8\"\n",
    );
    let mut config = fixture.config();
    config.shutdown_timeout = Duration::from_millis(100);
    let mut workspace = Workspace::start_with_workspace_disk(config, &base).unwrap();
    let directory = workspace.directory().to_owned();
    assert_eq!(
        workspace
            .finish_workspace_disk(&destination)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::TimedOut
    );
    assert!(directory.exists());
    assert!(!destination.exists());
    super::test_support::write_executable(
        &fixture.0.join("img"),
        "#!/bin/sh\nprintf converted > \"$7\"\n",
    );
    workspace.finish_workspace_disk(&destination).unwrap();
    assert_eq!(fs::read(destination).unwrap(), b"converted");
    assert!(!directory.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn qemu_launch_preserves_guest_devices_and_boot_order() {
    let fixture = Fixture::new("ready");
    let base = fixture.0.join("workspace-base");
    let input = fixture.0.join("input,with-comma");
    fs::write(&base, b"workspace base").unwrap();
    fs::write(&input, b"input").unwrap();
    for (network, workspace_disk, input_disk) in [
        (None, false, false),
        (Some("user,id=net0"), false, false),
        (
            Some("user,id=net0,hostfwd=tcp:127.0.0.2:31234-10.0.2.15:8080"),
            false,
            false,
        ),
        (None, true, false),
        (None, true, true),
    ] {
        let mut config = fixture.config();
        config.network = network.map(|netdev| NetworkConfig {
            forwards: if netdev.contains("hostfwd") {
                vec![TcpForward {
                    host: "127.0.0.2:31234".parse().unwrap(),
                    guest: "10.0.2.15:8080".parse().unwrap(),
                }]
            } else {
                vec![]
            },
            ..Default::default()
        });
        let mut workspace = Workspace::start_inner(
            config,
            workspace_disk.then_some(base.as_path()),
            input_disk.then_some(input.as_path()),
        )
        .unwrap();
        let directory = workspace.directory();
        let kernel = fixture.0.join("kernel");
        let initramfs = fixture.0.join("initramfs");
        let drive = |name| {
            format!(
                "file={},if=virtio,format=qcow2,werror=report",
                directory.join(name).display()
            )
        };
        let root = drive("overlay.qcow2");
        let data = drive("workspace.qcow2");
        let input = format!(
            "file={},if=virtio,format=raw,readonly=on",
            input.display().to_string().replace(',', ",,")
        );
        let socket = format!(
            "socket,id=control,path={}",
            directory.join("control.sock").display()
        );
        let mut expected = vec![
            "-enable-kvm",
            "-cpu",
            "host",
            "-m",
            "256",
            "-smp",
            "1",
            "-nodefaults",
            "-no-reboot",
            "-display",
            "none",
        ];
        let netdev = format!(
            "stream,id=net0,server=off,addr.type=unix,addr.path={}",
            directory.join("passt.sock").display()
        );
        if network.is_some() {
            expected.extend([
                "-netdev",
                &netdev,
                "-device",
                "virtio-net-pci,netdev=net0,mac=52:54:00:12:34:56",
                "-serial",
                "stdio",
            ]);
        } else {
            expected.extend(["-net", "none"]);
        }
        expected.extend([
            "-kernel",
            kernel.to_str().unwrap(),
            "-initrd",
            initramfs.to_str().unwrap(),
            "-append",
            "console=ttyS0 quiet panic=-1",
        ]);
        // The host pauses a machine that has a workspace disk to copy it for a commit.
        let monitor = format!(
            "unix:{},server=on,wait=off",
            directory.join("control.qmp").display()
        );
        if workspace_disk && !input_disk {
            expected.extend(["-qmp", &monitor]);
        }
        expected.extend(["-drive", &root]);
        if workspace_disk {
            expected.extend(["-drive", &data]);
        }
        if input_disk {
            expected.extend(["-drive", &input]);
        }
        expected.extend([
            "-device",
            "virtio-serial-pci",
            "-chardev",
            &socket,
            "-device",
            "virtserialport,chardev=control,name=nestlet.control",
        ]);
        let argv = fs::read_to_string(fixture.0.join("args")).unwrap();
        assert_eq!(argv.lines().collect::<Vec<_>>(), expected);
        workspace.stop().unwrap();
    }
}

/// A descriptor to stand in for a TAP, so no privileges are needed.
#[cfg(target_os = "linux")]
fn stand_in_tap(bridge: &str) -> std::io::Result<nestlet_vmm::tap::Tap> {
    assert_eq!(bridge, "br0");
    Ok(nestlet_vmm::tap::Tap::from_parts(
        "nsttest".into(),
        fs::File::open("/dev/null")?.into(),
    ))
}

#[cfg(target_os = "linux")]
fn failing_tap(_: &str) -> std::io::Result<nestlet_vmm::tap::Tap> {
    Err(nestlet_vmm::tap::attach_error(
        std::io::ErrorKind::NotFound,
        "attach to bridge br0: no such interface",
    ))
}

#[cfg(target_os = "linux")]
#[test]
fn qemu_bridge_hands_its_tap_descriptor_and_own_mac_to_the_vm() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    let bridge = crate::BridgeAttachment {
        bridge: "br0".into(),
        mac: [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee],
        tap_source: stand_in_tap,
    };
    config.network = Some(NetworkConfig {
        bridge: Some(bridge),
        ..Default::default()
    });
    let mut workspace = Workspace::start(config).unwrap();
    let argv = fs::read_to_string(fixture.0.join("args")).unwrap();
    let netdev = argv
        .lines()
        .skip_while(|line| *line != "-netdev")
        .nth(1)
        .unwrap();
    let fd = netdev.strip_prefix("tap,id=net0,fd=").expect(netdev);
    assert!(fd.parse::<i32>().unwrap() > 2, "{netdev}");
    assert!(argv.contains("-device\nvirtio-net-pci,netdev=net0,mac=02:aa:bb:cc:dd:ee\n"));
    assert!(!argv.contains("hostfwd") && !argv.contains("br=br0"));
    workspace.stop().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_tap_that_cannot_be_created_fails_the_start_before_qemu_runs() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    config.network = Some(NetworkConfig {
        bridge: Some(crate::BridgeAttachment {
            bridge: "br0".into(),
            mac: [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee],
            tap_source: failing_tap,
        }),
        ..Default::default()
    });
    let error = Workspace::start(config).err().unwrap();
    assert!(
        error.to_string().contains("cannot attach the network: "),
        "{error}"
    );
    assert!(error.network_unavailable, "{error}");
    assert!(!fixture.0.join("args").exists(), "QEMU must not launch");
}

#[cfg(target_os = "linux")]
#[test]
fn invalid_bridge_requests_fail_before_launch() {
    let ok = crate::BridgeAttachment::new("br0").unwrap();
    assert_eq!(ok.mac[0] & 3, 2, "locally administered unicast");
    let forward = TcpForward {
        host: "127.0.0.1:31234".parse().unwrap(),
        guest: "10.0.2.15:8080".parse().unwrap(),
    };
    let mut multicast = ok.clone();
    multicast.mac[0] = 0x03;
    for (bridge, forwards, text) in [
        (ok.clone(), vec![forward], "host forwards"),
        (
            crate::BridgeAttachment {
                bridge: "br0,id=x".into(),
                ..ok.clone()
            },
            vec![],
            "invalid bridge name",
        ),
        (multicast, vec![], "unicast"),
    ] {
        let fixture = Fixture::new("ready");
        let mut config = fixture.config();
        config.network = Some(NetworkConfig {
            forwards,
            bridge: Some(bridge),
            ..Default::default()
        });
        let error = Workspace::start(config).err().unwrap();
        assert!(error.to_string().contains(text), "{error}");
        assert!(!fixture.0.join("args").exists(), "QEMU must not launch");
    }
}

fn system_config(fixture: &Fixture, firmware: bool) -> crate::SystemWorkspaceConfig {
    let mut header = [0u8; 104];
    header[..4].copy_from_slice(b"QFI\xfb");
    header[4..8].copy_from_slice(&3u32.to_be_bytes());
    header[20..24].copy_from_slice(&16u32.to_be_bytes());
    header[24..32].copy_from_slice(&(1u64 << 30).to_be_bytes());
    header[36..40].copy_from_slice(&1u32.to_be_bytes());
    header[40..48].copy_from_slice(&(2u64 << 16).to_be_bytes());
    header[48..56].copy_from_slice(&(1u64 << 16).to_be_bytes());
    header[56..60].copy_from_slice(&1u32.to_be_bytes());
    header[96..100].copy_from_slice(&4u32.to_be_bytes());
    header[100..104].copy_from_slice(&104u32.to_be_bytes());
    fs::write(fixture.0.join("base"), header).unwrap();
    let info = if cfg!(target_os = "linux") {
        r#"{"filename":"base","format":"qcow2"}"#
    } else {
        r#"[{"filename":"base","format":"qcow2"}]"#
    };
    super::test_support::write_executable(
        &fixture.0.join("img"),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = info ]; then echo '{info}'; elif [ \"$1\" = check ]; then :; else printf overlay > \"$8\"; fi\n"
        ),
    );
    fs::write(fixture.0.join("OVMF_CODE.fd"), b"code").unwrap();
    fs::write(fixture.0.join("OVMF_VARS.fd"), b"vars").unwrap();
    let mut backend = crate::QemuBackend::new(fixture.0.join("qemu"), fixture.0.join("img"));
    if firmware {
        backend = backend.with_firmware(crate::Firmware {
            code: fixture.0.join("OVMF_CODE.fd"),
            vars_template: fixture.0.join("OVMF_VARS.fd"),
        });
    }
    crate::SystemWorkspaceConfig {
        filesystems: Vec::new(),
        run_root: None,
        pin: None,
        restore: None,
        backend: std::sync::Arc::new(backend),
        resources: crate::MachineResources::default(),
        system_disk: fixture.0.join("base"),
        disk_root: fixture.0.clone(),
        network: None,
        volumes: Vec::new(),
        startup_timeout: Duration::from_secs(2),
        shutdown_timeout: Duration::from_secs(2),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn system_disk_boots_through_firmware_without_a_kernel() {
    let fixture = Fixture::new("ready");
    let mut config = system_config(&fixture, true);
    config.network = Some(NetworkConfig {
        bridge: Some(crate::BridgeAttachment {
            bridge: "br0".into(),
            mac: [0x02, 1, 2, 3, 4, 5],
            tap_source: stand_in_tap,
        }),
        ..Default::default()
    });
    let mut workspace = Workspace::start_system(config).unwrap();
    let directory = workspace.directory();
    let argv = fs::read_to_string(fixture.0.join("args")).unwrap();
    for kernel_flag in ["-kernel", "-initrd", "-append", "-bios"] {
        assert!(!argv.lines().any(|line| line == kernel_flag), "{argv}");
    }
    assert!(argv.contains("-machine\nq35\n"));
    assert!(argv.contains(&format!(
        "if=pflash,format=raw,unit=0,readonly=on,file={}\n",
        fixture.0.join("OVMF_CODE.fd").display()
    )));
    let vars = directory.join("vars.fd");
    assert!(argv.contains(&format!(
        "if=pflash,format=raw,unit=1,file={}\n",
        vars.display()
    )));
    assert_eq!(fs::read(&vars).unwrap(), b"vars");
    assert_eq!(
        fs::read(fixture.0.join("OVMF_VARS.fd")).unwrap(),
        b"vars",
        "the template is never the instance store"
    );
    assert!(argv.contains(&format!(
        "file={},if=virtio,format=qcow2,werror=report,id=system\n",
        directory.join("overlay.qcow2").display()
    )));
    assert!(argv.contains(&format!(
        "unix:{},server=on,wait=off\n",
        directory.join("control.qmp").display()
    )));
    assert!(argv.contains("-netdev\ntap,id=net0,fd="));
    workspace.stop().unwrap();
}

#[test]
fn system_disk_start_is_rejected_before_any_resource() {
    let fixture = Fixture::new("ready");
    let error = Workspace::start_system(system_config(&fixture, false))
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("does not support system disk boot"),
        "{error}"
    );

    let fixture = Fixture::new("ready");
    let mut config = system_config(&fixture, true);
    config.disk_root = fixture.0.join("elsewhere");
    fs::create_dir(&config.disk_root).unwrap();
    let error = Workspace::start_system(config).err().unwrap();
    assert!(
        error.to_string().contains("outside the authorized root"),
        "{error}"
    );

    let fixture = Fixture::new("ready");
    let mut config = system_config(&fixture, true);
    config.resources.memory_mib = 0;
    assert!(Workspace::start_system(config).is_err());
    assert!(!fixture.0.join("args").exists(), "QEMU must not launch");
}

#[test]
fn direct_boot_is_unchanged_when_firmware_is_declared() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    // The firmware of a direct boot is its own setting, not the backend's UEFI one.
    config.firmware = Some("/qboot.rom".into());
    config.backend = std::sync::Arc::new(
        crate::QemuBackend::new(fixture.0.join("qemu"), fixture.0.join("img")).with_firmware(
            crate::Firmware {
                code: "/code".into(),
                vars_template: "/vars".into(),
            },
        ),
    );
    let mut workspace = Workspace::start(config).unwrap();
    let argv = fs::read_to_string(fixture.0.join("args")).unwrap();
    assert!(argv.contains("-kernel\n") && !argv.contains("pflash") && !argv.contains("q35"));
    assert!(argv.contains("-bios\n/qboot.rom\n"), "{argv}");
    workspace.stop().unwrap();
}

#[test]
fn qemu_uses_requested_machine_resources() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    config.resources = crate::MachineResources {
        cpus: 2,
        memory_mib: 512,
    };
    let mut workspace = Workspace::start(config).unwrap();
    let argv = fs::read_to_string(fixture.0.join("args")).unwrap();
    assert!(argv.contains("-m\n512\n-smp\n2\n"));
    workspace.stop().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn networking_is_opt_in_and_rules_reach_qemu() {
    let fixture = Fixture::new("ready");
    let mut offline = Workspace::start(fixture.config()).unwrap();
    let args = fs::read_to_string(fixture.0.join("args")).unwrap();
    assert!(args.contains("-net\nnone\n"));
    assert!(!args.contains("-netdev\n"));
    assert!(offline.forwarded_endpoints().is_empty());
    offline.stop().unwrap();

    let mut config = fixture.config();
    config.network = Some(NetworkConfig {
        forwards: vec![TcpForward {
            host: "127.0.0.2:31234".parse().unwrap(),
            guest: "10.0.2.15:8080".parse().unwrap(),
        }],
        ..Default::default()
    });
    let mut online = Workspace::start(config).unwrap();
    let args = fs::read_to_string(fixture.0.join("args")).unwrap();
    assert!(args.contains("-netdev\nstream,id=net0,server=off,addr.type=unix,addr.path="));
    let passt = fs::read_to_string(fixture.0.join("passt-args")).unwrap();
    assert!(
        passt.contains("--tcp-ports\n127.0.0.2/31234:8080\n"),
        "{passt}"
    );
    assert!(passt.contains("--no-map-gw\n"), "{passt}");
    assert!(args.contains("-device\nvirtio-net-pci,netdev=net0,mac=52:54:00:12:34:56\n"));
    assert_eq!(
        online.forwarded_endpoints(),
        &["127.0.0.2:31234".parse().unwrap()]
    );
    online.stop().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn detected_guest_network_failure_is_reported_without_console_output() {
    let fixture = Fixture::new("network_failure");
    let mut config = fixture.config();
    config.network = Some(NetworkConfig::default());
    let error = Workspace::start(config).unwrap_err();
    assert!(
        error.cause.contains("guest network setup failed"),
        "{error}"
    );
    assert!(!error.to_string().contains("guest secret"));
    assert!(error.cleanup.is_none());
    assert!(error.pending.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn forward_listeners_belong_to_independent_instances() {
    let fixture = Fixture::new("forward");
    let first_addr = "127.0.0.1:31231".parse().unwrap();
    let second_addr = "127.0.0.1:31232".parse().unwrap();
    let first_path = fixture.0.join("127.0.0.1:31231");
    let second_path = fixture.0.join("127.0.0.1:31232");
    let config = |host| {
        let mut config = fixture.config();
        config.network = Some(NetworkConfig {
            forwards: vec![TcpForward {
                host,
                guest: "10.0.2.15:8080".parse().unwrap(),
            }],
            ..Default::default()
        });
        config
    };
    let mut first = Workspace::start(config(first_addr)).unwrap();
    let mut second = Workspace::start(config(second_addr)).unwrap();
    assert_eq!(first.forwarded_endpoints(), &[first_addr]);
    assert_eq!(second.forwarded_endpoints(), &[second_addr]);
    let probe = |path: &std::path::Path| {
        let mut stream = UnixStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut result = [0; 5];
        stream.read_exact(&mut result).unwrap();
        assert_eq!(&result, b"owned");
    };
    probe(&first_path);
    probe(&second_path);
    first.stop().unwrap();
    assert!(UnixStream::connect(&first_path).is_err());
    probe(&second_path);
    second.stop().unwrap();
    assert!(UnixStream::connect(&second_path).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn network_start_failure_reports_rule_and_owned_cleanup() {
    let fixture = Fixture::new("exit");
    let mut config = fixture.config();
    config.network = Some(NetworkConfig {
        forwards: vec![TcpForward {
            host: "127.0.0.1:31235".parse().unwrap(),
            guest: "10.0.2.15:8080".parse().unwrap(),
        }],
        ..Default::default()
    });
    let error = Workspace::start(config).unwrap_err();
    assert!(error.cause.contains("127.0.0.1:31235"));
    assert!(error.cause.contains("controlled QEMU failure"));
    assert!(error.cleanup.is_none());
    assert!(error.pending.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn invalid_forwards_fail_before_preparation() {
    let fixture = Fixture::new("ready");
    for (host, guest) in [
        ("0.0.0.0:1234", "10.0.2.15:80"),
        ("192.0.2.1:1234", "10.0.2.15:80"),
        ("127.0.0.1:0", "10.0.2.15:80"),
        ("127.0.0.1:1234", "10.0.2.15:0"),
    ] {
        let mut config = fixture.config();
        config.backend = fixture.backend(&fixture.0.join("missing"));
        config.network = Some(NetworkConfig {
            forwards: vec![TcpForward {
                host: host.parse().unwrap(),
                guest: guest.parse().unwrap(),
            }],
            ..Default::default()
        });
        let error = Workspace::start(config).unwrap_err();
        assert!(error.cause.contains("invalid TCP forward"), "{error}");
        assert!(error.cause.contains(host), "{error}");
        assert!(error.preparation.is_none());
        assert!(error.pending.is_none());
    }
}

#[test]
fn ready_stop_is_idempotent_and_instances_are_independent() {
    let fixture = Fixture::new("ready");
    let mut first = Workspace::start(fixture.config()).unwrap();
    let mut second = Workspace::start(fixture.config()).unwrap();
    let first_dir = first.directory().to_owned();
    let second_dir = second.directory().to_owned();
    assert_ne!(first_dir, second_dir);
    assert!(first.is_running().unwrap());
    first.stop().unwrap();
    first.stop().unwrap();
    assert!(!first.is_running().unwrap());
    assert!(!first_dir.exists());
    assert!(second_dir.join("overlay.qcow2").exists());
    assert!(second.is_running().unwrap());
    second.stop().unwrap();
    assert!(!second_dir.exists());
    assert_eq!(fs::read(fixture.0.join("base")).unwrap(), b"base");
}

#[test]
fn readiness_failures_are_distinct() {
    for (mode, expected) in [
        ("invalid", "invalid readiness"),
        ("disconnect", "disconnected"),
        ("exit", "exited before readiness"),
        ("timeout", "deadline"),
    ] {
        let fixture = Fixture::new(mode);
        let mut config = fixture.config();
        // Only the last case waits for it: starting a new script can take longer on macOS.
        config.startup_timeout =
            Duration::from_millis(if mode == "timeout" { 300 } else { 10_000 });
        let error = Workspace::start(config).unwrap_err();
        if mode == "exit" {
            assert!(error.to_string().contains("controlled QEMU failure"));
            assert!(error.to_string().len() < 8500);
        }
        assert!(error.to_string().contains(expected), "{mode}: {error}");
        assert!(error.cleanup.is_none(), "{mode}: {error}");
        assert!(error.pending.is_none());
    }
}

#[test]
fn launch_failure_cleans_prepared_resources() {
    let fixture = Fixture::new("ready");
    let mut config = fixture.config();
    config.backend = std::sync::Arc::new(crate::QemuBackend::new(
        fixture.0.join("missing"),
        fixture.0.join("img"),
    ));
    let error = Workspace::start(config).unwrap_err();
    assert!(error.to_string().contains("launch"));
    assert!(error.cleanup.is_none());
}

#[test]
fn cleanup_failure_is_reported_and_can_be_retried() {
    let fixture = Fixture::new("ready");
    let mut workspace = Workspace::start(fixture.config()).unwrap();
    let directory = workspace.directory().to_owned();
    let moved = directory.with_extension("moved");
    fs::rename(&directory, &moved).unwrap();
    fs::write(&directory, b"blocker").unwrap();
    let error = workspace.stop().unwrap_err().to_string();
    assert!(error.contains("remove"));
    assert!(error.contains(directory.to_str().unwrap()));
    fs::remove_file(&directory).unwrap();
    fs::rename(&moved, &directory).unwrap();
    workspace.stop().unwrap();
    assert!(!directory.exists());
}

#[test]
fn failed_start_preserves_readiness_and_cleanup_failures() {
    let fixture = Fixture::new("invalid_cleanup");
    let mut error = Workspace::start(fixture.config()).unwrap_err();
    assert!(error.cause.contains("invalid readiness"));
    assert!(error.cleanup.as_ref().unwrap().contains("remove"));
    let mut pending = error.pending.take().unwrap();
    let directory = pending.directory().to_owned();
    fs::remove_file(&directory).unwrap();
    fs::rename(directory.with_extension("moved"), &directory).unwrap();
    pending.stop().unwrap();
    assert!(!directory.exists());
}

#[test]
fn serialized_concurrent_stop_is_idempotent() {
    let fixture = Fixture::new("ready");
    let workspace = std::sync::Arc::new(std::sync::Mutex::new(
        Workspace::start(fixture.config()).unwrap(),
    ));
    let directory = workspace.lock().unwrap().directory().to_owned();
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let workspace = workspace.clone();
            std::thread::spawn(move || workspace.lock().unwrap().stop().unwrap())
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert!(!directory.exists());
}
