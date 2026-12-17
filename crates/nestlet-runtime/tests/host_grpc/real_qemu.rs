use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};

use hyper_util::rt::TokioIo;
use nestlet_runtime::BackendConfig;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UnixStream},
    time::{sleep, timeout},
};
use tonic::{
    Request,
    client::Grpc,
    codec::ProstCodec,
    transport::{Channel, Endpoint},
};

use super::host::{
    CreateWorkspaceRequest, FailureKind, GetWorkspaceRequest, LoopbackEndpoint,
    ReleaseWorkspaceRequest, RenewWorkspaceRequest, RenewWorkspaceResponse, Workspace,
    WorkspaceState,
};

const EXPIRED: &str = "58abb619-2c9b-4c0c-bd30-9b39a8b53423";
const FIRST: &str = "58abb619-2c9b-4c0c-bd30-9b39a8b53424";
const SECOND: &str = "58abb619-2c9b-4c0c-bd30-9b39a8b53425";
const WAIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);

#[path = "real_cli.rs"]
mod cli;
#[cfg(feature = "fault-injection")]
#[path = "real_faults.rs"]
mod faults;
#[path = "real_foreground.rs"]
mod foreground;
#[path = "real_parity.rs"]
mod parity;

fn run(command: &mut Command) {
    let output = command.output().expect("start fixture command");
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

struct Launcher {
    child: Child,
    gate: PathBuf,
    runtime: PathBuf,
    cache: PathBuf,
}

impl Drop for Launcher {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Let a blocked helper settle and let outstanding leases expire before stopping the host.
            let _ = fs::write(&self.gate, b"");
            let started = Instant::now();
            while started.elapsed() < WAIT {
                if started.elapsed() > Duration::from_secs(4)
                    && fs::read_dir(&self.runtime).is_ok_and(|mut items| items.next().is_none())
                {
                    break;
                }
                std::thread::sleep(POLL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Cache entries are read-only directories; leave them removable with the temporary directory.
        if let Ok(entries) = fs::read_dir(&self.cache) {
            for entry in entries.flatten() {
                let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o700));
            }
        }
    }
}

fn launch(
    root: &Path,
    agent: Option<&Path>,
    shell: Option<&Path>,
    guest_statistics: bool,
) -> Launcher {
    launch_with(root, agent, shell, guest_statistics, false)
}

/// `machines` also serves the machines API over the same host, with the configured `fixture` image.
fn launch_with(
    root: &Path,
    agent: Option<&Path>,
    shell: Option<&Path>,
    guest_statistics: bool,
    machines: bool,
) -> Launcher {
    launch_configured(root, agent, shell, guest_statistics, machines, None)
}

/// As [`launch_with`], with the keys of `system` (an object) added to the host's `system` section.
fn launch_configured(
    root: &Path,
    agent: Option<&Path>,
    shell: Option<&Path>,
    guest_statistics: bool,
    machines: bool,
    system: Option<serde_json::Value>,
) -> Launcher {
    let BackendConfig::Qemu { qemu, qemu_img } = crate::registry::selected_backend() else {
        panic!("this test drives QEMU only")
    };
    let fixture = PathBuf::from(
        env::var_os("NESTLET_CONTROL_SMOKE_FIXTURE").expect("pinned control fixture required"),
    );
    let helper = PathBuf::from(
        env::var_os("NESTLET_OCI_HELPER").expect("static OCI preparation helper required"),
    );
    run(Command::new("sha256sum")
        .args(["-c", "SHA256SUMS"])
        .current_dir(&fixture));
    assert!(fs::read_to_string(fixture.join("SHA256SUMS")).unwrap().lines().any(|line| line == "ae7da825289cca9cee75ed889a796bde3e526de9ce25b34d754b8c0622af17f4  initramfs.cpio.gz"));
    println!("pinned control fixture: {}", fixture.display());
    let build = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oci/build.sh");
    let mut image = Command::new("bash");
    image
        .arg(build)
        .arg(root.join("oci"))
        .env_remove("NESTLET_CLI_SMOKE_SHELL");
    if let Some(shell) = shell {
        image.env("NESTLET_CLI_SMOKE_SHELL", shell);
    }
    run(&mut image);
    if machines {
        // The same image with a non-default user, to compare what the configured identity applies.
        let mut user = Command::new("bash");
        user.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oci/build.sh"))
            .arg(root.join("oci-user"))
            .env("NESTLET_OCI_USER", "1000:1000")
            .env_remove("NESTLET_CLI_SMOKE_SHELL");
        run(&mut user);
    }
    let initramfs = root.join("initramfs.cpio.gz");
    fs::copy(fixture.join("initramfs.cpio.gz"), &initramfs).unwrap();
    fs::set_permissions(&initramfs, fs::Permissions::from_mode(0o600)).unwrap();
    fs::copy(helper, root.join("nestlet-oci-prepare")).unwrap();
    run(Command::new("bash").args(["-c", "set -euo pipefail; printf 'nestlet-oci-prepare\\n' | cpio -o -H newc | gzip -n >> initramfs.cpio.gz"]).current_dir(root));
    if let Some(agent) = agent {
        fs::copy(agent, root.join("agent")).expect("copy rebuilt static guest agent");
        run(Command::new("bash")
            .args(["-c", "set -euo pipefail; printf 'agent\\n' | cpio -o -H newc | gzip -n >> initramfs.cpio.gz"])
            .current_dir(root));
    }
    let raw = root.join("blank.raw");
    let blank = root.join("blank.qcow2");
    fs::File::create(&raw)
        .unwrap()
        .set_len(128 * 1024 * 1024)
        .unwrap();
    run(Command::new("mkfs.ext4").args(["-q", "-F"]).arg(&raw));
    run(
        Command::new(qemu_img.as_ref().expect("resolved backend image utility"))
            .args(["convert", "-f", "raw", "-O", "qcow2"])
            .arg(&raw)
            .arg(&blank),
    );
    let runtime = root.join("runtime");
    let cache = root.join("cache");
    fs::create_dir(&runtime).unwrap();
    fs::create_dir(&cache).unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
    let gate = root.join("continue");
    let mkfs = root.join("gated-mkfs");
    fs::write(
        &mkfs,
        r#"#!/bin/sh
set -eu
if [ ! -e "$NESTLET_SMOKE_ENTERED" ]; then
    touch "$NESTLET_SMOKE_ENTERED"
    timeout 20 sh -c 'while [ ! -e "$NESTLET_SMOKE_GATE" ]; do sleep 0.05; done'
fi
exec mkfs.ext4 "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&mkfs, fs::Permissions::from_mode(0o700)).unwrap();
    let config = root.join("host.json");
    let mut settings = json!({
        "socket": root.join("host.sock"), "images": { "fixture": root.join("oci/layout") },
        "lease_ms": 3000, "max_records": 3, "max_active": 2,
        "foreground_guest_statistics": guest_statistics,
        "backend": { "kind": "qemu", "qemu": qemu, "qemu_img": qemu_img },
        "assets": { "kernel": fixture.join("bzImage"), "initramfs": initramfs,
            "boot_image": fixture.join("base.qcow2"), "blank_disk": blank,
            "cache_dir": cache, "mkfs_ext4": mkfs }
    });
    if machines {
        // Image machines boot like workspaces; the firmware files only have to exist.
        let (store, code, vars) = (
            root.join("store"),
            root.join("code.fd"),
            root.join("vars.fd"),
        );
        fs::create_dir(&store).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&code, b"").unwrap();
        fs::write(&vars, b"").unwrap();
        settings["system"] = json!({
            "store": store, "firmware": { "code": code, "vars_template": vars }, "max_machines": 2,
            "nat": true
        });
    }
    if let Some(system) = system {
        settings["system"]
            .as_object_mut()
            .expect("a machines host")
            .extend(system.as_object().expect("system keys").clone());
    }
    if machines {
        settings["images"]["fixture-user"] = json!(root.join("oci-user/layout"));
    }
    if shell.is_some() {
        settings["default_image"] = json!("fixture");
        settings["default_shell"] = json!(["/bin/sh"]);
        settings["max_records"] = json!(16);
    }
    fs::write(&config, serde_json::to_vec(&settings).unwrap()).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_nestlet-host"))
        .arg(config)
        .env("TMPDIR", &runtime)
        .env("NESTLET_SMOKE_ENTERED", root.join("entered"))
        .env("NESTLET_SMOKE_GATE", &gate)
        .spawn()
        .expect("launch nestlet-host");
    Launcher {
        child,
        gate,
        runtime,
        cache,
    }
}

async fn channel(socket: PathBuf) -> Channel {
    loop {
        let socket = socket.clone();
        let connector = tower::service_fn(move |_| {
            let socket = socket.clone();
            async move { UnixStream::connect(socket).await.map(TokioIo::new) }
        });
        if let Ok(channel) = Endpoint::from_static("http://localhost")
            .connect_with_connector(connector)
            .await
        {
            return channel;
        }
        sleep(POLL).await;
    }
}

async fn rpc<I, O>(channel: &Channel, path: &'static str, message: I) -> O
where
    I: prost::Message + Send + 'static,
    O: prost::Message + Default + Send + 'static,
{
    rpc_within(channel, path, message, Duration::from_secs(2)).await
}

async fn rpc_within<I, O>(channel: &Channel, path: &'static str, message: I, within: Duration) -> O
where
    I: prost::Message + Send + 'static,
    O: prost::Message + Default + Send + 'static,
{
    let mut client = Grpc::new(channel.clone());
    client.ready().await.unwrap();
    let mut request = Request::new(message);
    request.set_timeout(within);
    client
        .unary(
            request,
            tonic::codegen::http::uri::PathAndQuery::from_static(path),
            ProstCodec::default(),
        )
        .await
        .unwrap_or_else(|error| panic!("{path}: {error}"))
        .into_inner()
}

async fn start(channel: &Channel, id: &str, body: &str) {
    let status: Workspace = rpc(
        channel,
        "/nestlet.host.v1.WorkspacesService/CreateWorkspace",
        CreateWorkspaceRequest {
            workspace_id: id.into(),
            image_id: "fixture".into(),
            argv: vec!["/workload".into(), "serve-http".into()],
            env: [("EXTRA".into(), body.into())].into(),
            guest_tcp_port: 8080,
        },
    )
    .await;
    assert_eq!(status.state(), WorkspaceState::Starting);
}

async fn inspect(channel: &Channel, id: &str) -> Workspace {
    rpc(
        channel,
        "/nestlet.host.v1.WorkspacesService/GetWorkspace",
        GetWorkspaceRequest {
            workspace_id: id.into(),
        },
    )
    .await
}

async fn renew(channel: &Channel, id: &str) {
    let reply: RenewWorkspaceResponse = rpc(
        channel,
        "/nestlet.host.v1.WorkspacesService/RenewWorkspace",
        RenewWorkspaceRequest {
            workspace_id: id.into(),
        },
    )
    .await;
    assert_eq!(reply.lease_remaining_ms, 3000);
}

async fn released(channel: &Channel, id: &str) {
    loop {
        let status = inspect(channel, id).await;
        assert!(status.endpoint.is_none(), "{status:?}");
        match status.state() {
            WorkspaceState::Released => return,
            WorkspaceState::Releasing => sleep(POLL).await,
            _ => panic!("workspace did not release: {status:?}"),
        }
    }
}

async fn probe(endpoint: &LoopbackEndpoint) -> std::io::Result<Vec<u8>> {
    let addr = (
        endpoint.host.as_str(),
        u16::try_from(endpoint.port).unwrap(),
    );
    let mut stream = TcpStream::connect(addr).await?;
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut bytes = Vec::new();
    stream.take(1024).read_to_end(&mut bytes).await?;
    Ok(bytes)
}

async fn http(channel: &Channel, id: &str, endpoint: &LoopbackEndpoint, body: &str) {
    assert_eq!(endpoint.host, "127.0.0.1");
    let bytes = timeout(Duration::from_secs(10), async {
        loop {
            renew(channel, id).await;
            if let Ok(Ok(bytes)) = timeout(Duration::from_millis(500), probe(endpoint)).await
                && !bytes.is_empty()
            {
                return bytes;
            }
            sleep(POLL).await;
        }
    })
    .await
    .expect("application did not become ready");
    let response = String::from_utf8(bytes).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response:?}");
    assert_eq!(
        response.split_once("\r\n\r\n").unwrap().1,
        format!("{body}\n")
    );
}

async fn release(channel: &Channel, id: &str) {
    let status: Workspace = rpc(
        channel,
        "/nestlet.host.v1.WorkspacesService/ReleaseWorkspace",
        ReleaseWorkspaceRequest {
            workspace_id: id.into(),
        },
    )
    .await;
    assert!(status.endpoint.is_none(), "{status:?}");
    timeout(WAIT, released(channel, id)).await.unwrap();
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, pinned control fixture and static OCI preparation helper"]
async fn real_qemu_host_grpc() {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let launcher = launch(root.path(), None, None, false);
    let channel = timeout(
        Duration::from_secs(5),
        channel(root.path().join("host.sock")),
    )
    .await
    .unwrap();
    start(&channel, EXPIRED, "expired").await;
    timeout(Duration::from_secs(2), async {
        while !root.path().join("entered").exists() {
            sleep(POLL).await;
        }
    })
    .await
    .expect("preparation did not enter the gate before lease expiry");
    assert_eq!(
        inspect(&channel, EXPIRED).await.state(),
        WorkspaceState::Starting
    );
    timeout(Duration::from_secs(6), async {
        loop {
            let status = inspect(&channel, EXPIRED).await;
            assert!(status.endpoint.is_none());
            match status.state() {
                WorkspaceState::Starting => sleep(POLL).await,
                WorkspaceState::Releasing => {
                    assert_eq!(
                        status.primary_failure.unwrap().kind,
                        FailureKind::LeaseExpired as i32
                    );
                    break;
                }
                _ => panic!("expected expiry while preparation is gated: {status:?}"),
            }
        }
    })
    .await
    .unwrap();
    fs::write(&launcher.gate, b"").unwrap();
    timeout(WAIT, released(&channel, EXPIRED)).await.unwrap();
    assert!(fs::read_dir(&launcher.runtime).unwrap().next().is_none());

    start(&channel, FIRST, "first").await;
    start(&channel, SECOND, "second").await;
    let (a, b) = timeout(WAIT, async {
        loop {
            renew(&channel, FIRST).await;
            renew(&channel, SECOND).await;
            let a = inspect(&channel, FIRST).await;
            let b = inspect(&channel, SECOND).await;
            for status in [&a, &b] {
                assert!(
                    matches!(
                        status.state(),
                        WorkspaceState::Starting | WorkspaceState::Running
                    ),
                    "{status:?}"
                );
            }
            if let (Some(a), Some(b)) = (a.endpoint, b.endpoint) {
                break (a, b);
            }
            sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert_ne!(a.port, b.port);
    tokio::join!(
        http(&channel, FIRST, &a, "first"),
        http(&channel, SECOND, &b, "second"),
    );
    tokio::select! {
        () = release(&channel, FIRST) => {}
        _ = async {
            loop {
                renew(&channel, SECOND).await;
                sleep(Duration::from_millis(250)).await;
            }
        } => {}
    }
    assert!(
        TcpStream::connect((a.host.as_str(), u16::try_from(a.port).unwrap()))
            .await
            .is_err()
    );
    http(&channel, SECOND, &b, "second").await;
    release(&channel, SECOND).await;
    assert!(
        TcpStream::connect((b.host.as_str(), u16::try_from(b.port).unwrap()))
            .await
            .is_err()
    );
    assert!(fs::read_dir(&launcher.runtime).unwrap().next().is_none());
    let cached: Vec<_> = fs::read_dir(root.path().join("cache"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(cached.len(), 1);
    assert!(cached[0].join("disk.qcow2").is_file());
    fs::set_permissions(&cached[0], fs::Permissions::from_mode(0o700)).unwrap();
}
