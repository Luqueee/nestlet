//! Opt-in real-QEMU tests of the host's shutdown: SIGTERM while a machine starts and while one
//! runs ends the host with status 0 and leaves no QEMU of it behind.

use std::{
    collections::BTreeSet,
    env, fs,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::PathBuf,
    time::{Duration, Instant},
};

use tokio::time::{sleep, timeout};
use tonic::{Code, Request, client::Grpc, codec::ProstCodec, transport::Channel};

use super::wire;
use super::{Launcher, POLL, WAIT, channel, launch_with, load_fixtures};

/// The QEMU processes that are children of `parent`.
fn qemus(parent: u32) -> Vec<u32> {
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            // `pid (comm) state ppid ...`, where comm may hold spaces and parentheses.
            let (head, tail) = stat.rsplit_once(')')?;
            let comm = head.split_once('(')?.1;
            let ppid: u32 = tail.split_whitespace().nth(1)?.parse().ok()?;
            (ppid == parent && comm.starts_with("qemu")).then_some(pid)
        })
        .collect()
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only probes for the process.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

struct Fx {
    host: Launcher,
    channel: Channel,
    /// Every QEMU the host was seen to run.
    seen: BTreeSet<u32>,
    // The directory goes after the host.
    _root: tempfile::TempDir,
}

impl Drop for Fx {
    fn drop(&mut self) {
        for pid in &self.seen {
            if alive(*pid) {
                // SAFETY: SIGKILL to a QEMU this test started through its host.
                unsafe { libc::kill(*pid as i32, libc::SIGKILL) };
            }
        }
    }
}

impl Fx {
    async fn new() -> Self {
        let agent = PathBuf::from(
            env::var_os("NESTLET_FOREGROUND_AGENT").expect("rebuilt static guest agent required"),
        );
        let shell = PathBuf::from(
            env::var_os("NESTLET_CLI_SMOKE_SHELL").expect("static BusyBox shell required"),
        );
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let host = launch_with(root.path(), Some(&agent), Some(&shell), false);
        fs::write(&host.gate, b"").unwrap();
        let channel = timeout(WAIT, channel(root.path().join("host.sock")))
            .await
            .unwrap();
        load_fixtures(&channel, root.path()).await;
        Self {
            host,
            channel,
            seen: BTreeSet::new(),
            _root: root,
        }
    }

    fn create(
        &self,
        request_id: &str,
    ) -> tokio::task::JoinHandle<Result<wire::Machine, tonic::Status>> {
        let channel = self.channel.clone();
        let request = wire::CreateMachineRequest {
            request_id: request_id.into(),
            name: "shutdown".into(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: "fixture".into(),
            }),
            ownership_mode: wire::OwnershipMode::Lease as i32,
            ..Default::default()
        };
        tokio::spawn(async move {
            let mut client = Grpc::new(channel);
            client.ready().await.unwrap();
            let mut request = Request::new(request);
            request.set_timeout(WAIT);
            client
                .unary(
                    request,
                    "/nestlet.machines.v1.MachinesService/CreateMachine"
                        .parse()
                        .unwrap(),
                    ProstCodec::default(),
                )
                .await
                .map(tonic::Response::into_inner)
        })
    }

    /// Destroys the machine, leaving the prepared image cached for the next start.
    async fn delete(&self, id: &str) {
        let mut client = Grpc::new(self.channel.clone());
        client.ready().await.unwrap();
        let mut request = Request::new(wire::DeleteMachineRequest {
            machine_id: id.into(),
        });
        request.set_timeout(WAIT);
        let _: tonic::Response<wire::Machine> = client
            .unary(
                request,
                "/nestlet.machines.v1.MachinesService/DeleteMachine"
                    .parse()
                    .unwrap(),
                ProstCodec::default(),
            )
            .await
            .expect("delete the machine");
    }

    /// Waits for the host's first QEMU.
    async fn first_qemu(&mut self) {
        let host = self.host.child.id();
        let found = timeout(WAIT, async {
            loop {
                let found = qemus(host);
                if !found.is_empty() {
                    return found;
                }
                sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the host started no QEMU");
        self.seen.extend(found);
    }

    /// SIGTERM the host, and check that it exits with 0 and that none of its QEMUs is left.
    async fn terminate(&mut self) {
        let host = self.host.child.id();
        // SAFETY: SIGTERM to the host this test started.
        unsafe { libc::kill(host as i32, libc::SIGTERM) };
        let started = Instant::now();
        let status = loop {
            self.seen.extend(qemus(host));
            if let Some(status) = self.host.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                started.elapsed() < WAIT,
                "the host did not exit after SIGTERM"
            );
            sleep(Duration::from_millis(5)).await;
        };
        assert_eq!(
            status.code(),
            Some(0),
            "the host must exit 0 (signal {:?})",
            status.signal()
        );
        // Orphans, if any, are reaped by init; give that a moment.
        timeout(Duration::from_secs(10), async {
            while self.seen.iter().any(|pid| alive(*pid)) {
                sleep(POLL).await;
            }
        })
        .await
        .expect("a QEMU outlived its host");
        assert!(
            !self.host.has_instance_files(),
            "the host left its run files behind"
        );
    }
}

/// SIGTERM while a start is in progress: while the image is being prepared (`warm` false) or
/// while the machine itself boots from the already prepared image.
async fn sigterm_during_a_start(warm: bool) {
    let mut fx = Fx::new().await;
    if warm {
        let first = fx
            .create("00000000-0000-4000-8000-0000000000b0")
            .await
            .unwrap()
            .expect("create the first machine");
        fx.delete(&first.machine_id).await;
        assert!(qemus(fx.host.child.id()).is_empty());
    }
    let create = fx.create("00000000-0000-4000-8000-0000000000a1");
    fx.first_qemu().await;
    fx.terminate().await;
    // The start was cut short, not left to finish.
    let status = timeout(WAIT, create)
        .await
        .unwrap()
        .unwrap()
        .expect_err("a start that SIGTERM interrupted must fail");
    assert_ne!(status.code(), Code::Ok, "{status:?}");
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_sigterm_while_the_image_is_prepared_leaves_no_vm_and_exits_zero() {
    sigterm_during_a_start(false).await;
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_sigterm_during_a_start_leaves_no_vm_and_exits_zero() {
    sigterm_during_a_start(true).await;
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_sigterm_with_a_running_machine_leaves_no_vm_and_exits_zero() {
    let mut fx = Fx::new().await;
    let machine = fx
        .create("00000000-0000-4000-8000-0000000000a2")
        .await
        .unwrap()
        .expect("create a machine");
    assert_eq!(machine.state(), wire::MachineState::Running, "{machine:?}");
    fx.first_qemu().await;
    fx.terminate().await;
}

// A host that is killed cannot shut anything down: the kernel kills its machines with it, and
// the next host on the same store removes what the dead one left.

/// Virtual machines (not `qemu-img`) of this test; their command lines name the test's directory.
fn qemus_of(root: &std::path::Path) -> Vec<u32> {
    let root = root.to_string_lossy().into_owned();
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let comm = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            (comm.starts_with("qemu-system") && String::from_utf8_lossy(&cmdline).contains(&root))
                .then_some(pid)
        })
        .collect()
}

/// Instance directories left under the run roots of the host in `root`.
fn instance_dirs(root: &std::path::Path) -> Vec<PathBuf> {
    let mut roots = vec![root.join("runtime"), root.join("cache/.run")];
    if let Ok(hosts) = fs::read_dir(root.join("store/hosts")) {
        roots.extend(hosts.flatten().map(|host| host.path().join("run")));
    }
    roots
        .iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("nestlet-"))
        })
        .collect()
}

impl Fx {
    /// Waits for a virtual machine of this test to run.
    async fn first_vm(&self) {
        let root = self._root.path().to_owned();
        timeout(WAIT, async {
            while qemus_of(&root).is_empty() {
                sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the host started no virtual machine");
    }

    /// SIGKILL the host: no QEMU of this test may survive it.
    async fn kill_host(&mut self) {
        let root = self._root.path().to_owned();
        let before = qemus_of(&root);
        assert!(
            !before.is_empty(),
            "no QEMU of this test is running to be killed"
        );
        self.seen.extend(before);
        // SAFETY: SIGKILL to the host this test started.
        unsafe { libc::kill(self.host.child.id() as i32, libc::SIGKILL) };
        let status = self.host.child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        timeout(Duration::from_secs(10), async {
            while !qemus_of(&root).is_empty() {
                sleep(POLL).await;
            }
        })
        .await
        .expect("a QEMU outlived its killed host");
        self.seen.extend(qemus_of(&root));
    }

    /// Start a new host on the same store and wait until it serves.
    async fn restart(&mut self) {
        let root = self._root.path();
        let _ = fs::remove_file(root.join("host.sock"));
        self.host.child = std::process::Command::new(env!("CARGO_BIN_EXE_nestlet-host"))
            .arg(root.join("host.json"))
            .env("TMPDIR", root.join("runtime"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("NESTLET_SMOKE_ENTERED", root.join("entered"))
            .env("NESTLET_SMOKE_GATE", &self.host.gate)
            .spawn()
            .expect("restart nestlet-host");
        self.channel = timeout(WAIT, channel(root.join("host.sock")))
            .await
            .unwrap();
    }

    /// After a kill and a restart, the dead host's instance directories are gone.
    async fn killed_and_replaced(&mut self) {
        let root = self._root.path().to_owned();
        self.kill_host().await;
        assert!(
            !instance_dirs(&root).is_empty(),
            "a killed host should leave its instance directories for the next host"
        );
        self.restart().await;
        assert!(
            qemus_of(&root).is_empty(),
            "the next host left a QEMU of the dead one"
        );
        assert!(
            instance_dirs(&root).is_empty(),
            "the next host left {:?}",
            instance_dirs(&root)
        );
    }
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_sigkill_with_a_running_machine_leaves_no_vm_and_the_next_host_cleans_up() {
    let mut fx = Fx::new().await;
    let machine = fx
        .create("00000000-0000-4000-8000-0000000000c1")
        .await
        .unwrap()
        .expect("create a machine");
    assert_eq!(machine.state(), wire::MachineState::Running, "{machine:?}");
    fx.first_vm().await;
    fx.killed_and_replaced().await;
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_sigkill_while_the_image_is_prepared_leaves_no_vm_and_the_next_host_cleans_up() {
    let mut fx = Fx::new().await;
    let _create = fx.create("00000000-0000-4000-8000-0000000000c2");
    fx.first_vm().await;
    fx.killed_and_replaced().await;
}
