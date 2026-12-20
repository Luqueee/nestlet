//! Opt-in checks of a real Debian system disk (see `tests/fixtures/system-disk`).
//!
//! Run with `NESTLET_SYSTEM_DISK=/path/sealed.qcow2 cargo test --test system_disk -- --ignored`.
//! Needs KVM, `qemu-system-x86_64`, `qemu-img` and OVMF (`NESTLET_OVMF_CODE` and
//! `NESTLET_OVMF_VARS` override the Arch Linux paths).
use nestlet_runtime::{
    ExitStatus, Firmware, LogMode, MachineResources, NetworkConfig, ProcessOutcome, ProcessRequest,
    QemuBackend, SystemDiskStore, SystemWorkspaceConfig, Workspace,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

fn env(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name).map_or_else(|| default.into(), Into::into)
}

fn base_disk() -> PathBuf {
    PathBuf::from(
        std::env::var_os("NESTLET_SYSTEM_DISK").expect("set NESTLET_SYSTEM_DISK to a sealed disk"),
    )
}

fn config(network: bool) -> SystemWorkspaceConfig {
    let disk = base_disk();
    let root = disk.parent().unwrap().to_owned();
    config_at(disk, root, network)
}

fn backend() -> Arc<QemuBackend> {
    Arc::new(
        QemuBackend::new("qemu-system-x86_64".into(), "qemu-img".into()).with_firmware(Firmware {
            code: env("NESTLET_OVMF_CODE", "/usr/share/edk2/x64/OVMF_CODE.4m.fd"),
            vars_template: env("NESTLET_OVMF_VARS", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
        }),
    )
}

fn config_at(disk: PathBuf, disk_root: PathBuf, network: bool) -> SystemWorkspaceConfig {
    SystemWorkspaceConfig {
        filesystems: Vec::new(),
        backend: backend(),
        run_root: Some(disk_root.join("run")),
        pin: None,
        restore: None,
        resources: MachineResources {
            cpus: 2,
            memory_mib: 1024,
        },
        disk_root,
        system_disk: disk,
        network: network.then(NetworkConfig::default),
        volumes: Vec::new(),
        startup_timeout: Duration::from_secs(180),
        shutdown_timeout: Duration::from_secs(30),
    }
}

fn start(network: bool) -> Workspace {
    boot(config(network))
}

fn boot(config: SystemWorkspaceConfig) -> Workspace {
    let mut workspace = Workspace::start_system(config)
        .unwrap_or_else(|error| panic!("the Debian guest did not become ready: {error}"));
    workspace
        .enable_control(Duration::from_secs(60))
        .expect("guest control transition failed");
    workspace
}

/// Run `sh -c script` as guest root; returns the outcome and trimmed stdout.
fn sh(workspace: &Workspace, script: &str) -> (ProcessOutcome, String) {
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let sink = stdout.clone();
    let process = workspace
        .spawn(
            ProcessRequest {
                argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
                cwd: "/".into(),
                env: vec![(
                    "PATH".into(),
                    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
                )],
                use_proxy: false,
            },
            LogMode::Callbacks {
                stdout: Box::new(move |bytes| {
                    sink.lock().unwrap().extend_from_slice(bytes);
                    Ok(())
                }),
                stderr: Box::new(|_| Ok(())),
            },
            Duration::from_secs(30),
        )
        .unwrap_or_else(|error| panic!("{script:?} did not start: {error}"));
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = sender.send(process.wait());
    });
    let outcome = receiver
        .recv_timeout(Duration::from_secs(120))
        .unwrap_or_else(|_| panic!("{script:?} did not complete"));
    let text = String::from_utf8_lossy(&stdout.lock().unwrap())
        .trim()
        .to_owned();
    (outcome, text)
}

fn ok(workspace: &Workspace, script: &str) -> String {
    let (outcome, text) = sh(workspace, script);
    assert_eq!(
        outcome,
        ProcessOutcome::Exited(ExitStatus::Code(0)),
        "{script:?}: {text}"
    );
    text
}

#[test]
#[ignore = "requires KVM, QEMU, OVMF and NESTLET_SYSTEM_DISK"]
fn debian_boots_its_own_kernel_with_systemd_and_a_managed_agent() {
    let mut workspace = start(true);
    assert_eq!(ok(&workspace, "cat /proc/1/comm"), "systemd");
    assert!(ok(&workspace, ". /etc/os-release; echo $VERSION_ID").starts_with("13"));
    let guest = ok(&workspace, "uname -r");
    let host = String::from_utf8(
        std::process::Command::new("uname")
            .arg("-r")
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(
        guest.contains("deb13") && guest != host.trim(),
        "guest kernel {guest:?}, host {host:?}"
    );
    assert_eq!(
        ok(&workspace, "systemctl is-active nestlet-agent"),
        "active"
    );
    assert_eq!(
        ok(&workspace, "systemctl is-enabled nestlet-agent"),
        "enabled"
    );
    // Control must not depend on guest networking.
    let link = ok(
        &workspace,
        "ip -o link | awk -F': ' '$2 != \"lo\" {print $2; exit}'",
    );
    ok(&workspace, &format!("ip link set dev {link} down"));
    assert_eq!(ok(&workspace, "echo still-controlled"), "still-controlled");
    workspace.stop().unwrap();
}

#[test]
#[ignore = "requires KVM, QEMU, OVMF and NESTLET_SYSTEM_DISK"]
fn a_captured_disk_boots_children_that_keep_files_not_processes_and_outlive_the_parent() {
    let root = base_disk()
        .parent()
        .unwrap()
        .join(format!("capture-{}", std::process::id()));
    let store = SystemDiskStore::open(&root).unwrap();
    store.import_base("a0", "node", &base_disk()).unwrap();
    let (mut parent, lease) = from_store(&store, "a0");
    ok(
        &parent,
        "echo before > /root/marker; setsid sleep 3602 </dev/null >/dev/null 2>&1 & sync",
    );
    let parent_boot = ok(&parent, "cat /proc/sys/kernel/random/boot_id");
    let child_of = |frozen: &std::sync::Arc<nestlet_runtime::FrozenDisk>| {
        let mut config = config_at(frozen.path().to_owned(), root.clone(), false);
        config.pin = Some(frozen.clone());
        boot(config)
    };

    let first = parent.capture_disk(&root, Duration::from_secs(30)).unwrap();
    ok(&parent, "echo after > /root/after; sync");
    let mut child = child_of(&first);
    assert_eq!(ok(&child, "cat /root/marker"), "before");
    assert_ne!(
        ok(&child, "cat /proc/sys/kernel/random/boot_id"),
        parent_boot
    );
    assert_eq!(
        sh(&child, "ls /root/after").0,
        ProcessOutcome::Exited(ExitStatus::Code(2))
    );
    assert_eq!(
        sh(&child, "pgrep -f '[s]leep 3602'").0,
        ProcessOutcome::Exited(ExitStatus::Code(1))
    );
    // The source keeps running, with its process and its later write.
    assert_eq!(ok(&parent, "cat /root/after"), "after");
    ok(&parent, "pgrep -f '[s]leep 3602'");

    // A second capture chains on the first and sees the later write.
    ok(&parent, "echo third > /root/after; sync");
    let second = parent.capture_disk(&root, Duration::from_secs(30)).unwrap();
    let mut grandchild = child_of(&second);
    assert_eq!(ok(&grandchild, "cat /root/after"), "third");
    assert_eq!(ok(&child, "ls /root | tr '\\n' ' '").trim(), "marker");

    // Writes in a child never reach the source or the other child.
    ok(&child, "echo only-child > /root/child; sync");
    assert_eq!(
        ok(&parent, "ls /root | tr '\\n' ' '").trim(),
        "after marker"
    );
    assert_eq!(
        ok(&grandchild, "ls /root | tr '\\n' ' '").trim(),
        "after marker"
    );

    // Children survive the source: its names are gone but their chain is not.
    parent.stop().unwrap();
    drop(lease);
    assert_eq!(ok(&child, "cat /root/child"), "only-child");
    assert_eq!(ok(&grandchild, "cat /root/after"), "third");
    child.stop().unwrap();
    grandchild.stop().unwrap();
    // Every machine and handle that used the views is gone, so their names must be too.
    drop((first, second, child, grandchild, parent));
    let left: Vec<_> = std::fs::read_dir(root.join("captures"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "captures left behind: {left:?}");
    let run: Vec<_> = std::fs::read_dir(root.join("run")).unwrap().collect();
    assert!(run.is_empty(), "instance directories left behind");
    std::fs::remove_dir_all(root).unwrap();
}

/// Needs a disk sealed with an agent that predates `ResumableSession`.
#[test]
#[ignore = "requires KVM, QEMU, OVMF and NESTLET_OLD_AGENT_DISK"]
fn an_agent_that_cannot_resume_refuses_a_checkpoint_and_keeps_running() {
    let disk = PathBuf::from(
        std::env::var_os("NESTLET_OLD_AGENT_DISK").expect("set NESTLET_OLD_AGENT_DISK"),
    );
    let root = disk
        .parent()
        .unwrap()
        .join(format!("noresume-{}", std::process::id()));
    let store = SystemDiskStore::open(&root).unwrap();
    store.import_base("a0", "node", &disk).unwrap();
    let (mut parent, _lease) = from_store(&store, "a0");
    let error = parent
        .checkpoint(&root, &root.join("checkpoint-1"), Duration::from_secs(60))
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("cannot resume"), "{error}");
    assert!(!root.join("checkpoint-1").exists());
    assert_eq!(ok(&parent, "echo alive"), "alive");
    drop(parent);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires KVM, QEMU, OVMF and NESTLET_SYSTEM_DISK"]
fn a_checkpoint_restores_memory_and_processes_into_independent_machines() {
    let root = base_disk()
        .parent()
        .unwrap()
        .join(format!("checkpoint-{}", std::process::id()));
    let store = SystemDiskStore::open(&root).unwrap();
    store.import_base("a0", "node", &base_disk()).unwrap();
    let (mut parent, lease) = from_store(&store, "a0");
    // Disk state, RAM-only state (tmpfs) and a live process.
    ok(&parent, "echo disk > /root/disk-marker; sync");
    ok(&parent, "echo ram-before > /dev/shm/ram-marker");
    ok(&parent, "setsid sleep 3604 </dev/null >/dev/null 2>&1 &");
    let pid = ok(&parent, "sleep 1; pgrep -f '[s]leep 3604'");
    let boot = ok(&parent, "cat /proc/sys/kernel/random/boot_id");

    let checkpoint = parent
        .checkpoint(&root, &root.join("checkpoint-1"), Duration::from_secs(60))
        .unwrap();
    // The source keeps running and diverges.
    ok(&parent, "echo ram-after > /dev/shm/ram-marker");
    assert_eq!(ok(&parent, "echo still-controlled"), "still-controlled");

    let restore = || {
        let mut config = config_at(checkpoint.view.path().to_owned(), root.clone(), false);
        config.pin = Some(checkpoint.view.clone());
        config.restore = Some(nestlet_runtime::MemoryImage {
            memory: checkpoint.memory.clone(),
            vars: checkpoint.vars.clone(),
        });
        let mut workspace = Workspace::start_system(config).unwrap();
        workspace.enable_control(Duration::from_secs(60)).unwrap();
        workspace
    };
    let mut first = restore();
    // Same boot, same process, the RAM-only value from the checkpoint, the disk marker.
    assert_eq!(ok(&first, "cat /proc/sys/kernel/random/boot_id"), boot);
    assert_eq!(ok(&first, "pgrep -f '[s]leep 3604'"), pid);
    assert_eq!(ok(&first, "cat /dev/shm/ram-marker"), "ram-before");
    assert_eq!(ok(&first, "cat /root/disk-marker"), "disk");

    // A second restore is independent of the first and of the source.
    let mut second = restore();
    ok(
        &first,
        "echo first > /dev/shm/ram-marker; echo first > /root/only-first; sync",
    );
    assert_eq!(ok(&second, "cat /dev/shm/ram-marker"), "ram-before");
    assert_eq!(
        sh(&second, "ls /root/only-first").0,
        ProcessOutcome::Exited(ExitStatus::Code(2))
    );
    assert_eq!(ok(&parent, "cat /dev/shm/ram-marker"), "ram-after");

    // The checkpoint outlives its source.
    parent.stop().unwrap();
    drop(lease);
    let mut third = restore();
    assert_eq!(ok(&third, "cat /dev/shm/ram-marker"), "ram-before");
    for workspace in [&mut first, &mut second, &mut third] {
        workspace.stop().unwrap();
    }
    drop((first, second, third, parent, checkpoint));
    let left: Vec<_> = std::fs::read_dir(root.join("captures"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "captures left behind: {left:?}");
    std::fs::remove_dir_all(root).unwrap();
}

const SEAL: Duration = Duration::from_secs(90);

/// Boot generation `id` of `store` (pinned by the returned lease while the guest runs).
fn from_store(store: &SystemDiskStore, id: &str) -> (Workspace, nestlet_runtime::DiskLease) {
    let lease = store.lease(id).unwrap();
    let config = config_at(lease.path().to_owned(), store.root().to_owned(), false);
    (boot(config), lease)
}

fn leftovers(store: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(store.join("disks"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with('.'))
        .collect();
    names.sort();
    names
}

#[test]
#[ignore = "requires KVM, QEMU, OVMF and NESTLET_SYSTEM_DISK"]
fn graceful_seals_chain_into_paired_stages_that_roll_back() {
    let root = base_disk()
        .parent()
        .unwrap()
        .join(format!("store-test-{}", std::process::id()));
    let store = SystemDiskStore::open(&root).unwrap();
    for (id, role) in [("a0", "node-a"), ("b0", "node-b")] {
        store.import_base(id, role, &base_disk()).unwrap();
    }
    let pair = |a: &str, b: &str| {
        BTreeMap::from([
            ("node-a".to_owned(), a.to_owned()),
            ("node-b".to_owned(), b.to_owned()),
        ])
    };

    // Generation 1: both nodes converge, seal gracefully, and are published as one stage.
    let ((mut a, la), (mut b, lb)) = (from_store(&store, "a0"), from_store(&store, "b0"));
    ok(&a, "echo one > /root/marker; sync");
    ok(&b, "echo one > /root/marker; sync");
    let (m_a, m_b) = (
        a.seal(&store, "a1", "a0", SEAL).unwrap(),
        b.seal(&store, "b1", "b0", SEAL).unwrap(),
    );
    assert_eq!(
        (m_a.parent.as_deref(), m_b.parent.as_deref()),
        (Some("a0"), Some("b0"))
    );
    drop((la, lb));
    let first = store.publish_stage("web", pair("a1", "b1")).unwrap();
    assert_eq!(leftovers(&root), Vec::<String>::new());

    // Generation 2: node-a seals, node-b cannot power off. Nothing is force-stopped or published.
    let ((mut a, la), (mut b, lb)) = (from_store(&store, "a1"), from_store(&store, "b1"));
    assert_eq!(ok(&a, "cat /root/marker"), "one", "sealed state persisted");
    ok(&a, "echo two > /root/marker; sync");
    ok(
        &b,
        "echo two > /root/marker; sync; systemctl mask --runtime poweroff.target",
    );
    a.seal(&store, "a2", "a1", SEAL).unwrap();
    let error = b
        .seal(&store, "b2", "b1", Duration::from_secs(8))
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut, "{error}");
    assert!(b.is_running().unwrap(), "the guest must not be killed");
    assert!(store.manifest("b2").is_err());
    b.stop().unwrap();
    drop((la, lb));
    assert_eq!(
        store.stage("web", None).unwrap(),
        first,
        "the previous pair stays selected"
    );
    assert_eq!(leftovers(&root), Vec::<String>::new());

    // Referenced layers cannot be removed; the orphan a2 can.
    assert!(store.remove("a1").is_err() && store.remove("a0").is_err());
    store.remove("a2").unwrap();

    // Rolling back means selecting the earlier pair; it still has its own state only.
    let stage = store.stage("web", Some(1)).unwrap();
    let (mut a, _la) = from_store(&store, &stage.disks["node-a"]);
    assert_eq!(ok(&a, "cat /root/marker"), "one");
    a.stop().unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
#[ignore = "requires KVM, QEMU, OVMF and NESTLET_SYSTEM_DISK"]
fn instances_have_independent_identity_and_the_disk_is_only_read() {
    let disk = config(false).system_disk;
    let before = std::fs::metadata(&disk).unwrap();
    let identity = "cat /etc/machine-id; systemctl start ssh >&2; ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub";
    let (mut a, mut b) = (start(false), start(false));
    let (a_id, b_id) = (ok(&a, identity), ok(&b, identity));
    assert_ne!(a_id.lines().next(), b_id.lines().next(), "machine IDs");
    assert_ne!(a_id.lines().nth(1), b_id.lines().nth(1), "SSH host keys");
    assert_eq!(a_id.lines().next().unwrap().len(), 32);
    // A write in one guest is invisible to the other and to the sealed disk.
    ok(&a, "echo marker > /root/marker; sync");
    assert_eq!(ok(&b, "ls /root"), "");
    a.stop().unwrap();
    b.stop().unwrap();
    let after = std::fs::metadata(&disk).unwrap();
    assert_eq!(
        (before.len(), before.modified().unwrap()),
        (after.len(), after.modified().unwrap()),
        "the sealed disk was modified"
    );
}
