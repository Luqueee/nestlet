//! Opt-in real-QEMU parity of the workspace path (CLI) and the machines API over one OCI layout.
//!
//! The workspace half is the legacy path: run it only in a disposable, network-isolated VM.

use std::{
    collections::BTreeMap,
    env, fs,
    future::Future,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use tokio::time::{sleep, timeout};
use tonic::transport::Channel;

use super::super::host::{ListWorkspacesRequest, ListWorkspacesResponse, WorkspaceState};
use super::cli::{capture, success};
use super::{POLL, WAIT, channel, launch_with, release, rpc, rpc_within};
use super::{
    http as workspace_http, inspect as workspace, renew as renew_workspace,
    start as start_workspace,
};

#[allow(dead_code, unused_imports)]
pub(super) mod wire {
    tonic::include_proto!("nestlet.machines.v1");
}

const DEFAULT_ID: &str = "00000000-0000-4000-8000-0000000000a1";
const SERVE_ID: &str = "00000000-0000-4000-8000-0000000000a2";
const CREATE_DEFAULT: &str = "00000000-0000-4000-8000-0000000000b1";
const CREATE_SERVE: &str = "00000000-0000-4000-8000-0000000000b2";

type Tree = BTreeMap<PathBuf, (u32, i64, i64, Vec<u8>)>;

/// Mode, mtime and bytes of every entry; reads do not change them.
fn snapshot(dir: &Path, into: &mut Tree) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        let bytes = if meta.is_file() {
            fs::read(&path).unwrap()
        } else {
            Vec::new()
        };
        into.insert(
            path.clone(),
            (meta.mode(), meta.mtime(), meta.mtime_nsec(), bytes),
        );
        if meta.is_dir() {
            snapshot(&path, into);
        }
    }
}

/// The legacy workspace path must never touch a developer host or a network.
fn require_disposable_vm() {
    assert_eq!(
        env::var("NESTLET_PARITY_DISPOSABLE_VM").as_deref(),
        Ok("1"),
        "legacy workspace tests run only in an isolated, disposable, network-less VM; set NESTLET_PARITY_DISPOSABLE_VM=1 there"
    );
    for entry in fs::read_dir("/sys/class/net").unwrap() {
        let entry = entry.unwrap();
        let up = fs::read_to_string(entry.path().join("operstate")).unwrap_or_default();
        assert!(
            entry.file_name() == "lo" || up.trim() == "down",
            "network interface {:?} is not down: refusing to run outside an isolated VM",
            entry.file_name()
        );
    }
}

async fn empty(runtime: &Path) {
    timeout(WAIT, async {
        while fs::read_dir(runtime).unwrap().next().is_some() {
            sleep(POLL).await;
        }
    })
    .await
    .expect("host runtime directory was not cleaned");
}

async fn workspaces(channel: &Channel) -> ListWorkspacesResponse {
    rpc(
        channel,
        "/nestlet.host.v1.WorkspacesService/ListWorkspaces",
        ListWorkspacesRequest::default(),
    )
    .await
}

async fn machine(channel: &Channel, id: &str) -> wire::Machine {
    rpc(
        channel,
        "/nestlet.machines.v1.MachinesService/GetMachine",
        wire::GetMachineRequest {
            machine_id: id.into(),
        },
    )
    .await
}

async fn renew(channel: &Channel, id: &str) {
    let _: wire::Machine = rpc(
        channel,
        "/nestlet.machines.v1.MachinesService/RenewMachineLease",
        wire::RenewMachineLeaseRequest {
            machine_id: id.into(),
        },
    )
    .await;
}

/// Runs `work` while renewing the machine's lease.
async fn leased<T>(channel: &Channel, id: &str, work: impl Future<Output = T>) -> T {
    tokio::select! {
        value = work => value,
        _ = async {
            loop {
                renew(channel, id).await;
                sleep(Duration::from_millis(250)).await;
            }
        } => unreachable!(),
    }
}

async fn until(
    channel: &Channel,
    id: &str,
    done: impl Fn(&wire::Machine) -> bool,
) -> wire::Machine {
    leased(channel, id, async {
        timeout(WAIT, async {
            loop {
                let status = machine(channel, id).await;
                if done(&status) {
                    return status;
                }
                sleep(POLL).await;
            }
        })
        .await
        .expect("machine did not reach the expected state")
    })
    .await
}

async fn create(channel: &Channel, request_id: &str) -> String {
    let created: wire::Machine = rpc_within(
        channel,
        "/nestlet.machines.v1.MachinesService/CreateMachine",
        wire::CreateMachineRequest {
            request_id: request_id.into(),
            name: "parity".into(),
            configured_image_id: "fixture".into(),
            ownership_mode: wire::OwnershipMode::Lease as i32,
            ..Default::default()
        },
        WAIT,
    )
    .await;
    assert_eq!(created.state(), wire::MachineState::Running, "{created:?}");
    created.machine_id
}

async fn start(channel: &Channel, id: &str, request_id: &str, argv: &[&str]) {
    let request = wire::StartMachineWorkloadRequest {
        request_id: request_id.into(),
        machine_id: id.into(),
        image_default: argv.is_empty(),
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        ..Default::default()
    };
    leased(channel, id, async {
        let _: wire::Machine = rpc_within(
            channel,
            "/nestlet.machines.v1.MachinesService/StartMachineWorkload",
            request,
            WAIT,
        )
        .await;
    })
    .await;
}

async fn delete(channel: &Channel, id: &str) -> wire::Machine {
    rpc_within(
        channel,
        "/nestlet.machines.v1.MachinesService/DeleteMachine",
        wire::DeleteMachineRequest {
            machine_id: id.into(),
        },
        WAIT,
    )
    .await
}

fn workload(status: &wire::Machine) -> &wire::WorkloadStatus {
    status.workload.as_ref().expect("workload status")
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM in a disposable network-less VM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_workspace_machine_parity() {
    require_disposable_vm();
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
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false, true);
    fs::write(&host.gate, b"").unwrap();
    let channel = timeout(WAIT, channel(root.path().join("host.sock")))
        .await
        .unwrap();
    let config = root.path().join("host.json");
    let layout = root.path().join("oci/layout");
    let mut before = Tree::new();
    snapshot(&layout, &mut before);
    assert!(!before.is_empty());

    // Same image, same Entrypoint + Cmd: only `/workload default-args` exits 17.
    let legacy = capture(&config, &["run", "fixture"], None).await;
    success(&legacy, 17);
    assert_eq!(legacy.stdout, b"oci-default-argv\n");
    assert!(legacy.stderr.is_empty());
    assert!(workspaces(&channel).await.workspaces.is_empty());
    empty(&host.runtime).await;

    let id = create(&channel, CREATE_DEFAULT).await;
    start(&channel, &id, DEFAULT_ID, &[]).await;
    let exited = until(&channel, &id, |m| {
        m.workload
            .as_ref()
            .is_some_and(|w| w.state() == wire::WorkloadState::Exited)
    })
    .await;
    let status = workload(&exited);
    assert_eq!(
        status.exit.as_ref().and_then(|exit| exit.outcome.as_ref()),
        Some(&wire::process_exit::Outcome::Code(17))
    );
    assert!(
        status.failure.is_empty() && status.cleanup_failure.is_empty() && !status.release_on_exit
    );
    // Unlike a workspace, which is gone after its command, the machine keeps the retained result.
    let retained = leased(&channel, &id, machine(&channel, &id)).await;
    assert_eq!(retained.state(), wire::MachineState::Running);
    assert_eq!(workload(&retained), status);
    let deleted = delete(&channel, &id).await;
    assert_eq!(
        deleted.state(),
        wire::MachineState::Destroyed,
        "{deleted:?}"
    );
    assert!(deleted.cleanup_failure.is_empty());
    empty(&host.runtime).await;

    // Cleanup with a live process: the workspace is released from outside, the machine is deleted.
    let serving = {
        let config = config.clone();
        tokio::spawn(async move {
            capture(&config, &["run", "fixture", "/workload", "serve"], None).await
        })
    };
    let workspace = timeout(WAIT, async {
        loop {
            if let Some(found) = workspaces(&channel)
                .await
                .workspaces
                .into_iter()
                .find(|item| item.state() == WorkspaceState::Running)
            {
                return found.workspace_id;
            }
            sleep(POLL).await;
        }
    })
    .await
    .expect("serving workspace did not run");
    release(&channel, &workspace).await;
    let ended = timeout(WAIT, serving)
        .await
        .expect("CLI outlived its released workspace")
        .unwrap();
    println!("legacy released CLI exit: {:?}", ended.status.code());
    empty(&host.runtime).await;

    let id = create(&channel, CREATE_SERVE).await;
    start(&channel, &id, SERVE_ID, &["/workload", "serve"]).await;
    until(&channel, &id, |m| {
        m.workload
            .as_ref()
            .is_some_and(|w| w.state() == wire::WorkloadState::Running)
    })
    .await;
    let deleted = delete(&channel, &id).await;
    assert_eq!(
        deleted.state(),
        wire::MachineState::Destroyed,
        "{deleted:?}"
    );
    assert!(deleted.cleanup_failure.is_empty());
    let after = machine(&channel, &id).await;
    assert_eq!(after.state(), wire::MachineState::Destroyed);
    let w = workload(&after);
    assert!(
        w.exit.is_none()
            && !matches!(
                w.state(),
                wire::WorkloadState::Running | wire::WorkloadState::Starting
            )
    );
    empty(&host.runtime).await;

    let mut after = Tree::new();
    snapshot(&layout, &mut after);
    assert!(before == after, "the configured OCI layout changed");
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_machine_client_loss_during_start() {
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
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false, true);
    fs::write(&host.gate, b"").unwrap();
    let channel = timeout(WAIT, channel(root.path().join("host.sock")))
        .await
        .unwrap();

    // The caller vanishes at different points of the start; the same request must then be
    // replayable and yield exactly one running workload that a delete fully cleans up.
    for (round, delay_ms) in [0u64, 2, 20, 150].into_iter().enumerate() {
        let id = create(
            &channel,
            &format!("00000000-0000-4000-8000-0000000001{round:02}"),
        )
        .await;
        let request_id = format!("00000000-0000-4000-8000-0000000002{round:02}");
        let lost = tokio::spawn({
            let (channel, id, request_id) = (channel.clone(), id.clone(), request_id.clone());
            async move { start(&channel, &id, &request_id, &["/workload", "serve"]).await }
        });
        sleep(Duration::from_millis(delay_ms)).await;
        lost.abort();
        let _ = lost.await;

        start(&channel, &id, &request_id, &["/workload", "serve"]).await;
        let running = until(&channel, &id, |m| {
            m.workload
                .as_ref()
                .is_some_and(|w| w.state() == wire::WorkloadState::Running)
        })
        .await;
        let status = workload(&running);
        assert!(
            status.failure.is_empty() && status.cleanup_failure.is_empty(),
            "{status:?}"
        );

        let deleted = delete(&channel, &id).await;
        assert_eq!(
            deleted.state(),
            wire::MachineState::Destroyed,
            "{deleted:?}"
        );
        assert!(deleted.cleanup_failure.is_empty());
        empty(&host.runtime).await;
    }
}

/// Makes a directory impossible to empty until dropped; a failed test still lets the temporary
/// directory be removed.
struct Unremovable(PathBuf);

impl Unremovable {
    fn new(dir: &Path) -> Self {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o500)).unwrap();
        Self(dir.to_owned())
    }
    fn release(&self) {
        fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

impl Drop for Unremovable {
    fn drop(&mut self) {
        self.release();
    }
}

fn instance_dir(runtime: &Path) -> PathBuf {
    let mut dirs: Vec<_> = fs::read_dir(runtime)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(dirs.len(), 1, "expected one instance directory: {dirs:?}");
    dirs.remove(0)
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_machine_cleanup_failure_is_retained_then_retried() {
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
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false, true);
    fs::write(&host.gate, b"").unwrap();
    let channel = timeout(WAIT, channel(root.path().join("host.sock")))
        .await
        .unwrap();

    // A cleanup that cannot remove the machine's files is reported, keeps the machine, and
    // succeeds once the obstacle is gone: by an explicit delete in the first round and by the
    // host's own expiry of the unrenewed lease in the second.
    for round in 0..2u8 {
        let id = create(
            &channel,
            &format!("00000000-0000-4000-8000-0000000003{round:02}"),
        )
        .await;
        start(
            &channel,
            &id,
            &format!("00000000-0000-4000-8000-0000000004{round:02}"),
            &["/workload", "serve"],
        )
        .await;
        // The host makes the files inside an instance removable itself, so block the directory entry.
        assert!(instance_dir(&host.runtime).is_dir());
        let obstacle = Unremovable::new(&host.runtime);

        let failed = delete(&channel, &id).await;
        assert_eq!(
            failed.state(),
            wire::MachineState::CleanupFailed,
            "{failed:?}"
        );
        assert!(!failed.cleanup_failure.is_empty(), "{failed:?}");
        let kept = machine(&channel, &id).await;
        assert_eq!(kept.state(), wire::MachineState::CleanupFailed);
        assert!(
            fs::read_dir(&host.runtime).unwrap().next().is_some(),
            "resources were dropped although cleanup failed"
        );

        obstacle.release();
        let done = if round == 0 {
            delete(&channel, &id).await
        } else {
            timeout(WAIT, async {
                loop {
                    let status = machine(&channel, &id).await;
                    if status.state() == wire::MachineState::Destroyed {
                        return status;
                    }
                    sleep(POLL).await;
                }
            })
            .await
            .expect("the host did not retry the failed cleanup")
        };
        assert_eq!(done.state(), wire::MachineState::Destroyed, "{done:?}");
        assert!(done.cleanup_failure.is_empty(), "{done:?}");
        empty(&host.runtime).await;
    }
}

/// The user of the image configuration reaches the process of a machine: the default image runs as
/// root, the same image configured with another user runs as that user.
#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_machine_process_runs_as_the_image_user() {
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
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false, true);
    fs::write(&host.gate, b"").unwrap();
    let _channel = timeout(WAIT, channel(root.path().join("host.sock")))
        .await
        .unwrap();
    let config = root.path().join("host.json");
    for (image, identity) in [
        ("fixture", "uid=0 gid=0"),
        ("fixture-user", "uid=1000 gid=1000"),
    ] {
        let run = capture(&config, &["run", image, "/workload", "context"], None).await;
        success(&run, 0);
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            format!("cwd=/ {identity} FIXTURE=oci EXTRA=\n")
        );
    }
    empty(&host.runtime).await;
}

/// Old and new clients on one host: a legacy workspace is created, served and released over the
/// unchanged `WorkspacesService` wire path while a machine runs beside it.
#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture, static OCI helper, rebuilt static agent and static BusyBox shell"]
async fn real_qemu_workspace_and_machine_coexist() {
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
    let host = launch_with(root.path(), Some(&agent), Some(&shell), false, true);
    fs::write(&host.gate, b"").unwrap();
    let channel = timeout(WAIT, channel(root.path().join("host.sock")))
        .await
        .unwrap();

    start_workspace(&channel, super::FIRST, "legacy").await;
    let endpoint = timeout(WAIT, async {
        loop {
            renew_workspace(&channel, super::FIRST).await;
            if let Some(endpoint) = workspace(&channel, super::FIRST).await.endpoint {
                return endpoint;
            }
            sleep(POLL).await;
        }
    })
    .await
    .expect("legacy workspace did not publish its endpoint");
    workspace_http(&channel, super::FIRST, &endpoint, "legacy").await;

    let id = create(&channel, CREATE_SERVE).await;
    start(&channel, &id, SERVE_ID, &["/workload", "serve"]).await;
    until(&channel, &id, |m| {
        m.workload
            .as_ref()
            .is_some_and(|w| w.state() == wire::WorkloadState::Running)
    })
    .await;

    // Both are live at once: the workspace still answers and both inventories list their own.
    workspace_http(&channel, super::FIRST, &endpoint, "legacy").await;
    let listed = workspaces(&channel).await;
    assert!(
        listed.workspaces.iter().any(
            |item| item.workspace_id == super::FIRST && item.state() == WorkspaceState::Running
        ),
        "{listed:?}"
    );
    let listed: wire::ListMachinesResponse = rpc(
        &channel,
        "/nestlet.machines.v1.MachinesService/ListMachines",
        wire::ListMachinesRequest::default(),
    )
    .await;
    assert!(
        listed.machines.iter().any(|m| m.machine_id == id),
        "{listed:?}"
    );

    // Releasing the workspace leaves the machine running.
    tokio::select! {
        () = release(&channel, super::FIRST) => {}
        _ = async { loop { renew(&channel, &id).await; sleep(Duration::from_millis(250)).await; } } => {}
    }
    let kept = leased(&channel, &id, machine(&channel, &id)).await;
    assert_eq!(kept.state(), wire::MachineState::Running, "{kept:?}");
    let deleted = delete(&channel, &id).await;
    assert_eq!(
        deleted.state(),
        wire::MachineState::Destroyed,
        "{deleted:?}"
    );
    empty(&host.runtime).await;
}
