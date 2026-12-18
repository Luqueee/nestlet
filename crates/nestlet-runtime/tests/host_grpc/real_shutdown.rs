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
