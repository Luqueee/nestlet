use super::*;
use crate::{DiskAttach, MachineResources};
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;

fn scratch(name: &str) -> std::path::PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "nestlet-vmm-macos-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn args(command: &Command) -> Vec<String> {
    command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

fn has_pair(args: &[String], first: &str, second: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == first && pair[1] == second)
}

fn uefi<'a>(code: &'a Path, vars: &'a Path, loader: &'a Path) -> UefiBoot<'a> {
    UefiBoot {
        machine: "q35",
        cpu_model: "Skylake-Client,kvm=on",
        smc_osk: "key,with,commas",
        firmware_code: code,
        firmware_vars: vars,
        loader_disk: loader,
    }
}

fn spec<'a>(uefi_boot: UefiBoot<'a>, disks: &'a [DiskAttach<'a>]) -> MachineSpec<'a> {
    MachineSpec {
        platform: Platform::MACOS_X86_64,
        resources: MachineResources {
            cpus: 4,
            memory_mib: 6144,
        },
        boot: Boot::Uefi(uefi_boot),
        disks,
        network: None,
    }
}

fn root(path: &Path) -> DiskAttach<'_> {
    DiskAttach {
        path,
        role: DiskRole::Root,
        format: DiskFormat::Qcow2,
        read_only: false,
    }
}

#[test]
fn the_command_line_describes_the_saved_machine_and_never_a_kernel() {
    let (code, vars, loader) = (
        Path::new("/b/code,1.fd"),
        Path::new("/b/vars.fd"),
        Path::new("/b/oc.raw"),
    );
    let disk = Path::new("/w/root.qcow2");
    let disks = [root(disk)];
    let spec = spec(uefi(code, vars, loader), &disks);
    let Boot::Uefi(boot) = &spec.boot else {
        unreachable!()
    };
    let command = command(
        Path::new("qemu"),
        &spec,
        boot,
        false,
        Path::new("/w/control"),
        Path::new("/w/q"),
    )
    .unwrap();
    let args = args(&command);
    assert!(has_pair(&args, "-m", "6144"));
    assert!(has_pair(&args, "-smp", "4,cores=2,threads=2,sockets=1"));
    assert!(has_pair(&args, "-machine", "q35"));
    assert!(has_pair(
        &args,
        "-device",
        "isa-applesmc,osk=key,,with,,commas"
    ));
    assert!(has_pair(
        &args,
        "-drive",
        "if=pflash,format=raw,readonly=on,file=/b/code,,1.fd"
    ));
    assert!(has_pair(
        &args,
        "-drive",
        "id=OpenCoreBoot,if=none,snapshot=on,format=raw,file=/b/oc.raw"
    ));
    assert!(has_pair(
        &args,
        "-drive",
        "id=MacHDD,if=none,file=/w/root.qcow2,format=qcow2,discard=unmap,detect-zeroes=unmap"
    ));
    assert!(has_pair(&args, "-device", "ide-hd,bus=sata.4,drive=MacHDD"));
    assert!(has_pair(
        &args,
        "-chardev",
        "socket,id=control,path=/w/control"
    ));
    assert!(has_pair(&args, "-device", "isa-serial,chardev=control"));
    assert!(
        !args
            .iter()
            .any(|arg| arg == "-kernel" || arg == "-incoming" || arg == "-qmp")
    );
}

#[test]
fn a_restore_waits_for_its_state_over_qmp() {
    let (code, vars, loader, disk) = (
        Path::new("/c"),
        Path::new("/v"),
        Path::new("/l"),
        Path::new("/d"),
    );
    let disks = [root(disk)];
    let spec = spec(uefi(code, vars, loader), &disks);
    let Boot::Uefi(boot) = &spec.boot else {
        unreachable!()
    };
    let command = command(
        Path::new("qemu"),
        &spec,
        boot,
        true,
        Path::new("/w/control"),
        Path::new("/w/q"),
    )
    .unwrap();
    let args = args(&command);
    assert!(has_pair(&args, "-incoming", "defer"));
    assert!(has_pair(&args, "-qmp", "unix:/w/q,server=on,wait=off"));
}

#[test]
fn only_one_writable_root_disk_on_macos_is_accepted() {
    let (code, vars, loader, path) = (
        Path::new("/c"),
        Path::new("/v"),
        Path::new("/l"),
        Path::new("/d"),
    );
    let extra = || DiskAttach {
        path,
        role: DiskRole::Workspace,
        format: DiskFormat::Qcow2,
        read_only: false,
    };
    for disks in [vec![], vec![root(path), extra()], vec![extra()]] {
        let spec = spec(uefi(code, vars, loader), &disks);
        let Boot::Uefi(boot) = &spec.boot else {
            unreachable!()
        };
        let error = command(Path::new("qemu"), &spec, boot, false, path, path).unwrap_err();
        assert_eq!(
            error.kind(),
            io::ErrorKind::InvalidInput,
            "{} disks",
            disks.len()
        );
    }
    let disks = [root(path)];
    let mut linux = spec(uefi(code, vars, loader), &disks);
    linux.platform = Platform::LINUX_X86_64;
    let Boot::Uefi(boot) = &linux.boot else {
        unreachable!()
    };
    assert!(command(Path::new("qemu"), &linux, boot, false, path, path).is_err());
}

#[test]
fn the_host_must_expose_kvm_and_ignore_msrs() {
    let dir = scratch("host");
    let (kvm, msrs) = (dir.join("kvm"), dir.join("ignore_msrs"));
    fs::write(&kvm, b"").unwrap();
    fs::write(&msrs, "N\n").unwrap();
    let error = check_host(&kvm, &msrs).unwrap_err().to_string();
    assert!(
        error.contains("ignore_msrs=Y") && error.contains("\"N\""),
        "{error}"
    );
    fs::write(&msrs, "Y\n").unwrap();
    check_host(&kvm, &msrs).unwrap();
    assert!(
        check_host(&dir.join("missing"), &msrs)
            .unwrap_err()
            .to_string()
            .contains("cannot open")
    );
    assert!(
        check_host(&kvm, &dir.join("missing"))
            .unwrap_err()
            .to_string()
            .contains("cannot read")
    );
    fs::remove_dir_all(dir).unwrap();
}

/// A stand-in for QEMU's QMP socket. Returns the requests it received.
fn fake_qmp(
    path: &Path,
    statuses: &'static [&'static str],
    migrate: Value,
) -> JoinHandle<Vec<Value>> {
    let listener = UnixListener::bind(path).unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        writeln!(writer, r#"{{"QMP":{{"version":{{}},"capabilities":[]}}}}"#).unwrap();
        let (mut seen, mut statuses, mut line) = (Vec::new(), statuses.iter(), String::new());
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let request: Value = serde_json::from_str(&line).unwrap();
            line.clear();
            let reply = match request["execute"].as_str().unwrap() {
                "query-status" => {
                    json!({"return": {"status": statuses.next().unwrap(), "running": false}})
                }
                "query-migrate" => json!({"return": migrate}),
                "cont" => {
                    writeln!(writer, r#"{{"event":"RESUME"}}"#).unwrap();
                    json!({"return": {}})
                }
                _ => json!({"return": {}}),
            };
            writeln!(writer, "{reply}").unwrap();
            seen.push(request);
        }
        seen
    })
}

fn idle_child() -> Child {
    Command::new("sleep").arg("30").spawn().unwrap()
}

#[test]
fn restore_loads_the_state_then_resumes() {
    let dir = scratch("restore");
    let socket = dir.join("q");
    let server = fake_qmp(
        &socket,
        &["inmigrate", "paused"],
        json!({"status": "active"}),
    );
    let mut child = idle_child();
    restore(
        &mut child,
        &socket,
        Path::new("/s/state.mapped"),
        Duration::from_secs(10),
    )
    .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let seen = server.join().unwrap();
    let commands: Vec<_> = seen
        .iter()
        .map(|r| r["execute"].as_str().unwrap())
        .collect();
    assert_eq!(
        commands,
        [
            "qmp_capabilities",
            "migrate-set-capabilities",
            "migrate-set-parameters",
            "migrate-incoming",
            "query-status",
            "query-migrate",
            "query-status",
            "cont"
        ]
    );
    assert_eq!(seen[3]["arguments"]["uri"], "file:/s/state.mapped");
    assert_eq!(seen[2]["arguments"]["direct-io"], true);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_incoming_migration_is_reported_and_the_guest_is_never_resumed() {
    let dir = scratch("failed");
    let socket = dir.join("q");
    let server = fake_qmp(
        &socket,
        &["inmigrate"],
        json!({"status": "failed", "error-desc": "Length mismatch: pc.ram"}),
    );
    let mut child = idle_child();
    let error = restore(
        &mut child,
        &socket,
        Path::new("/s/state"),
        Duration::from_secs(10),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Length mismatch"), "{error}");
    child.kill().unwrap();
    child.wait().unwrap();
    let seen = server.join().unwrap();
    assert!(seen.iter().all(|request| request["execute"] != "cont"));
    fs::remove_dir_all(dir).unwrap();
}
