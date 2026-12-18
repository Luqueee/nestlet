//! Opt-in real-QEMU tests of the host's cleanup states, reached with the host's own fault
//! injection (`--features fault-injection`): a VM that is not terminated, a guest whose process
//! stop is not confirmed, and cleanup steps that fail or stall.
//!
//! Every test kills the QEMU processes of its host in `Drop`, because a host told to ignore a
//! termination leaves its VM running.

use std::{
    collections::BTreeSet,
    env, fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::json;
use tokio::time::{sleep, timeout};
use tonic::{Code, Request, client::Grpc, codec::ProstCodec, transport::Channel};

use super::wire;
use super::{Launcher, POLL, WAIT, channel, launch_configured, load_fixtures};

const SERVICE: &str = "/nestlet.machines.v1.MachinesService/";
/// A bound for the host's own retry of a failed cleanup: a grace, a sweep and the shutdown timeout.
const RETRY: Duration = Duration::from_secs(60);

/// A fault host and what it needs to be cleaned up after a failed test.
struct Fx {
    host: Launcher,
    channel: Channel,
    /// Every QEMU the host was seen to run.
    seen: Mutex<BTreeSet<u32>>,
    // The directory goes after the host.
    _root: tempfile::TempDir,
}

impl Drop for Fx {
    fn drop(&mut self) {
        // The host was told not to kill some VMs: kill them by the pids recorded and by whatever
        // it still has, before the host goes, since its children would then be orphaned.
        let mut pids = self.seen.lock().unwrap().clone();
        pids.extend(qemus(self.host.child.id()));
        for pid in pids {
            // SAFETY: SIGKILL to a process this test started through its host.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
    }
}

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

impl Fx {
    /// The QEMU processes the host runs now.
    fn qemus(&self) -> Vec<u32> {
        let found = qemus(self.host.child.id());
        self.seen.lock().unwrap().extend(&found);
        found
    }

    /// Whether the files of a machine are still on the host.
    fn files(&self) -> bool {
        fs::read_dir(&self.host.runtime).unwrap().next().is_some()
    }

    async fn files_gone(&self) {
        timeout(WAIT, async {
            while self.files() {
                sleep(POLL).await;
            }
        })
        .await
        .expect("the host's runtime directory was not cleaned");
    }

    async fn no_qemu(&self) {
        timeout(WAIT, async {
            while !self.qemus().is_empty() {
                sleep(POLL).await;
            }
        })
        .await
        .expect("a QEMU outlived its machine");
    }

    async fn call<I, O>(&self, method: &'static str, message: I) -> Result<O, Box<tonic::Status>>
    where
        I: prost::Message + Send + 'static,
        O: prost::Message + Default + Send + 'static,
    {
        let mut client = Grpc::new(self.channel.clone());
        client.ready().await.unwrap();
        let mut request = Request::new(message);
        request.set_timeout(WAIT);
        let path = format!("{SERVICE}{method}");
        client
            .unary(request, path.parse().unwrap(), ProstCodec::default())
            .await
            .map(tonic::Response::into_inner)
            .map_err(Box::new)
    }

    async fn create(
        &self,
        name: &str,
        mode: wire::OwnershipMode,
    ) -> Result<wire::Machine, Box<tonic::Status>> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        self.call(
            "CreateMachine",
            wire::CreateMachineRequest {
                request_id: format!(
                    "00000000-0000-4000-8000-{:012x}",
                    NEXT.fetch_add(1, Ordering::SeqCst)
                ),
                name: name.into(),
                image: Some(wire::ImageRef {
                    host_id: String::new(),
                    reference: "fixture".into(),
                }),
                ownership_mode: mode as i32,
                ..Default::default()
            },
        )
        .await
    }

    async fn running(&self, name: &str, mode: wire::OwnershipMode) -> String {
        let machine = self.create(name, mode).await.expect("create a machine");
        assert_eq!(machine.state(), wire::MachineState::Running, "{machine:?}");
        machine.machine_id
    }

    async fn get(&self, id: &str) -> wire::Machine {
        self.call(
            "GetMachine",
            wire::GetMachineRequest {
                machine_id: id.into(),
            },
        )
        .await
        .expect("get the machine")
    }

    async fn delete(&self, id: &str) -> wire::Machine {
        self.call(
            "DeleteMachine",
            wire::DeleteMachineRequest {
                machine_id: id.into(),
            },
        )
        .await
        .expect("delete the machine")
    }

    async fn renew(&self, id: &str) -> Result<wire::Machine, Box<tonic::Status>> {
        self.call(
            "RenewMachineLease",
            wire::RenewMachineLeaseRequest {
                machine_id: id.into(),
            },
        )
        .await
    }

    /// Runs `work` while renewing the machine's lease.
    async fn renewing<T>(&self, id: &str, work: impl Future<Output = T>) -> T {
        tokio::select! {
            value = work => value,
            _ = async {
                loop {
                    let _ = self.renew(id).await;
                    sleep(Duration::from_millis(250)).await;
                }
            } => unreachable!(),
        }
    }

    /// Polls until the machine is `state`, within `within`.
    async fn until(&self, id: &str, state: wire::MachineState, within: Duration) -> wire::Machine {
        timeout(within, async {
            loop {
                let machine = self.get(id).await;
                if machine.state() == state {
                    return machine;
                }
                sleep(POLL).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("machine {id} did not become {state:?}"))
    }

    /// Attaches an owner stream; ending the returned task ends it.
    async fn own(&self, id: &str) -> tokio::task::JoinHandle<()> {
        let mut client = Grpc::new(self.channel.clone());
        client.ready().await.unwrap();
        let mut stream = client
            .server_streaming(
                Request::new(wire::OwnMachineRequest {
                    machine_id: id.into(),
                }),
                format!("{SERVICE}OwnMachine").parse().unwrap(),
                ProstCodec::<wire::OwnMachineRequest, wire::Machine>::default(),
            )
            .await
            .expect("own the machine")
            .into_inner();
        stream
            .message()
            .await
            .unwrap()
            .expect("the machine at attach");
        tokio::spawn(async move { while let Ok(Some(_)) = stream.message().await {} })
    }

    async fn serve(&self, id: &str) {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let request = wire::StartMachineWorkloadRequest {
            request_id: format!(
                "00000000-0000-4000-8001-{:012x}",
                NEXT.fetch_add(1, Ordering::SeqCst)
            ),
            machine_id: id.into(),
            argv: vec!["/workload".into(), "serve".into()],
            ..Default::default()
        };
        self.renewing(id, async {
            let _: wire::Machine = self
                .call("StartMachineWorkload", request)
                .await
                .expect("start the workload");
        })
        .await;
        self.renewing(id, async {
            timeout(WAIT, async {
                while self
                    .get(id)
                    .await
                    .workload
                    .is_none_or(|w| w.state() != wire::WorkloadState::Running)
                {
                    sleep(POLL).await;
                }
            })
            .await
            .expect("the workload did not run");
        })
        .await;
    }
}

/// A host with `faults`, serving at most `max_machines` machines, and its channel.
async fn fault_host(faults: serde_json::Value, max_machines: u32) -> Fx {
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
    let host = launch_configured(
        root.path(),
        Some(&agent),
        Some(&shell),
        false,
        Some(json!({ "faults": faults, "max_machines": max_machines })),
    );
    fs::write(&host.gate, b"").unwrap();
    let channel = timeout(WAIT, channel(root.path().join("host.sock")))
        .await
        .unwrap();
    load_fixtures(&channel, root.path()).await;
    Fx {
        host,
        channel,
        seen: Mutex::default(),
        _root: root,
    }
}

/// What ends a machine: the caller, the host's lease sweep or the loss of the owner stream.
#[derive(Clone, Copy, Debug)]
enum Retry {
    Delete,
    Lease,
    OwnerLoss,
}

/// A machine whose first cleanup fails with the VM left running: the failure is reported, the
/// VM, the files and the place in the machine limit are kept, and the retry named by `retry`
/// reaches `DESTROYED` with no VM and no files left. The host has one machine at most.
async fn retained_then_retried(fx: &Fx, retry: Retry) {
    let mode = match retry {
        Retry::OwnerLoss => wire::OwnershipMode::Stream,
        _ => wire::OwnershipMode::Lease,
    };
    let id = fx.running("a", mode).await;
    assert_eq!(fx.qemus().len(), 1);
    let failed = match retry {
        Retry::Delete => fx.delete(&id).await,
        Retry::Lease => {
            // Nobody renews: the lease lapses and the host reclaims the machine on its own.
            fx.until(&id, wire::MachineState::CleanupFailed, RETRY)
                .await
        }
        Retry::OwnerLoss => {
            fx.own(&id).await.abort();
            fx.until(&id, wire::MachineState::CleanupFailed, RETRY)
                .await
        }
    };
    assert_eq!(
        failed.state(),
        wire::MachineState::CleanupFailed,
        "{retry:?}: {failed:?}"
    );
    assert!(!failed.cleanup_failure.is_empty(), "{failed:?}");
    assert_eq!(fx.qemus().len(), 1, "{retry:?}: the VM must still run");
    assert!(
        fx.files(),
        "{retry:?}: resources were dropped although cleanup failed"
    );
    // The limit still counts the machine.
    let refused = fx
        .create("b", wire::OwnershipMode::Lease)
        .await
        .expect_err("limit");
    assert_eq!(refused.code(), Code::ResourceExhausted, "{refused:?}");

    let done = match retry {
        Retry::Delete => fx.delete(&id).await,
        _ => fx.until(&id, wire::MachineState::Destroyed, RETRY).await,
    };
    assert_eq!(
        done.state(),
        wire::MachineState::Destroyed,
        "{retry:?}: {done:?}"
    );
    assert!(done.cleanup_failure.is_empty(), "{done:?}");
    fx.no_qemu().await;
    fx.files_gone().await;
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell, and a host built with --features fault-injection"]
async fn real_qemu_fault_terminate_ignored_is_retained_then_retried() {
    let fx = fault_host(
        json!({
            "shutdown_timeout_ms": 1500,
            "qemu_terminate": { "mode": "ignore", "times": 1 },
        }),
        1,
    )
    .await;
    for retry in [Retry::Delete, Retry::Lease, Retry::OwnerLoss] {
        retained_then_retried(&fx, retry).await;
    }
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell, and a host built with --features fault-injection"]
async fn real_qemu_fault_terminate_delayed_past_the_shutdown_timeout() {
    let fx = fault_host(
        json!({
            "shutdown_timeout_ms": 1500,
            "qemu_terminate": { "mode": "delay", "delay_ms": 6000, "times": 1 },
        }),
        1,
    )
    .await;
    let id = fx.running("a", wire::OwnershipMode::Lease).await;
    let failed = fx.delete(&id).await;
    assert_eq!(
        failed.state(),
        wire::MachineState::CleanupFailed,
        "{failed:?}"
    );
    assert!(!failed.cleanup_failure.is_empty(), "{failed:?}");
    assert_eq!(fx.qemus().len(), 1, "the VM dies only after the delay");
    // The VM then ends on its own, and the retry finds it gone.
    fx.no_qemu().await;
    let done = fx.delete(&id).await;
    assert_eq!(done.state(), wire::MachineState::Destroyed, "{done:?}");
    fx.files_gone().await;
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell, and a host built with --features fault-injection"]
async fn real_qemu_fault_guest_stop_unconfirmed() {
    let fx = fault_host(
        json!({ "shutdown_timeout_ms": 1500, "guest_stop": { "mode": "unconfirmed" } }),
        1,
    )
    .await;
    let id = fx.running("a", wire::OwnershipMode::Lease).await;
    fx.serve(&id).await;
    let stopped = fx
        .renewing(&id, async {
            fx.call::<_, wire::Machine>(
                "StopMachine",
                wire::StopMachineRequest {
                    machine_id: id.clone(),
                },
            )
            .await
        })
        .await
        .expect_err("a process whose stop is not confirmed");
    assert_eq!(stopped.code(), Code::Internal, "{stopped:?}");
    let kept = fx.get(&id).await;
    assert_eq!(kept.state(), wire::MachineState::CleanupFailed, "{kept:?}");
    assert_eq!(fx.qemus().len(), 1, "the guest is left running");
    // A delete ends the VM, which settles the process.
    let done = fx.delete(&id).await;
    assert_eq!(done.state(), wire::MachineState::Destroyed, "{done:?}");
    fx.no_qemu().await;
    fx.files_gone().await;
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell, and a host built with --features fault-injection"]
async fn real_qemu_fault_cleanup_failure_at_instance_stop() {
    let fx = fault_host(
        json!({ "cleanup": { "step": "instance_stop", "mode": "fail", "times": 1 } }),
        1,
    )
    .await;
    for retry in [Retry::Delete, Retry::Lease, Retry::OwnerLoss] {
        retained_then_retried(&fx, retry).await;
    }
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell, and a host built with --features fault-injection"]
async fn real_qemu_fault_cleanup_failure_at_processes() {
    let fx = fault_host(
        json!({ "cleanup": { "step": "processes", "mode": "fail", "times": 1 } }),
        1,
    )
    .await;
    for retry in [Retry::Delete, Retry::Lease, Retry::OwnerLoss] {
        retained_then_retried(&fx, retry).await;
    }
}

/// A stalled cleanup step holds the machine: a second delete, a get, a renewal and the sweep
/// neither run a second cleanup nor see the machine destroyed before the step ends.
#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell, and a host built with --features fault-injection"]
async fn real_qemu_fault_cleanup_delay_races_concurrent_callers() {
    const STALL: Duration = Duration::from_secs(6);
    let fx = fault_host(
        json!({ "cleanup": {
            "step": "instance_stop", "mode": "delay",
            "delay_ms": STALL.as_millis() as u64, "times": 1,
        } }),
        1,
    )
    .await;
    let id = fx.running("a", wire::OwnershipMode::Lease).await;
    let begun = Instant::now();
    let first = fx.delete(&id);
    let racers = async {
        sleep(Duration::from_millis(500)).await;
        // Each observation is the state a caller saw and when it saw it.
        let mut seen = Vec::new();
        let second = fx.delete(&id);
        let observed = async {
            for _ in 0..4 {
                let state = fx.get(&id).await.state();
                seen.push((state, begun.elapsed()));
                if let Ok(renewed) = fx.renew(&id).await {
                    seen.push((renewed.state(), begun.elapsed()));
                }
                sleep(Duration::from_millis(500)).await;
            }
        };
        let (second, ()) = tokio::join!(second, observed);
        seen.push((second.state(), begun.elapsed()));
        seen
    };
    let (first, seen) = tokio::join!(first, racers);
    assert_eq!(first.state(), wire::MachineState::Destroyed, "{first:?}");
    assert!(begun.elapsed() >= STALL);
    for (state, at) in &seen {
        if *state == wire::MachineState::Destroyed {
            assert!(
                *at >= STALL,
                "destroyed reported after {at:?}, before the step ended"
            );
        }
    }
    assert_eq!(
        seen.last().map(|(state, _)| *state),
        Some(wire::MachineState::Destroyed),
        "{seen:?}"
    );
    assert_eq!(fx.get(&id).await.state(), wire::MachineState::Destroyed);
    fx.no_qemu().await;
    fx.files_gone().await;
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell, and a host built with --features fault-injection"]
async fn real_qemu_fault_applies_only_to_the_named_machine() {
    let fx = fault_host(
        json!({
            "shutdown_timeout_ms": 1500,
            "qemu_terminate": { "mode": "ignore", "times": 1, "machine_name": "a" },
        }),
        2,
    )
    .await;
    let a = fx.running("a", wire::OwnershipMode::Lease).await;
    let b = fx.running("b", wire::OwnershipMode::Lease).await;
    assert_eq!(fx.qemus().len(), 2);
    let healthy = fx.delete(&b).await;
    assert_eq!(
        healthy.state(),
        wire::MachineState::Destroyed,
        "{healthy:?}"
    );
    assert_eq!(fx.qemus().len(), 1, "only the faulty machine's VM remains");
    let failed = fx.delete(&a).await;
    assert_eq!(
        failed.state(),
        wire::MachineState::CleanupFailed,
        "{failed:?}"
    );
    assert_eq!(fx.qemus().len(), 1);
    let done = fx.delete(&a).await;
    assert_eq!(done.state(), wire::MachineState::Destroyed, "{done:?}");
    fx.no_qemu().await;
    fx.files_gone().await;
}
