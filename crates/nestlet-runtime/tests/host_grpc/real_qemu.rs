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
use tokio::{net::UnixStream, time::sleep};
use tonic::{
    Request,
    client::Grpc,
    codec::ProstCodec,
    transport::{Channel, Endpoint},
};

const WAIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);

#[path = "real_cli.rs"]
mod cli;
#[cfg(feature = "fault-injection")]
#[path = "real_faults.rs"]
mod faults;
#[path = "real_kept.rs"]
mod kept;
#[path = "real_nat.rs"]
mod nat;
#[path = "real_shutdown.rs"]
mod shutdown;

#[allow(dead_code, unused_imports)]
pub(super) mod wire {
    tonic::include_proto!("nestlet.machines.v1");
}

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
    config: PathBuf,
    data: PathBuf,
    entered: PathBuf,
}

impl Launcher {
    /// End the host with `signal` and wait for it.
    fn end(&mut self, signal: i32) -> std::process::ExitStatus {
        // SAFETY: a signal to the host this launcher started.
        assert_eq!(unsafe { libc::kill(self.child.id() as i32, signal) }, 0);
        self.child.wait().unwrap()
    }

    /// Start the host again on the same configuration and store.
    fn respawn(&mut self) {
        self.child = spawn_host(
            &self.config,
            &self.runtime,
            &self.data,
            &self.entered,
            &self.gate,
        );
    }
    /// Whether any instance directory is left: machines prepared from an image run under
    /// `<cache>/.run` (on the cache's file system), others under the host's `TMPDIR`.
    fn has_instance_files(&self) -> bool {
        [self.runtime.clone(), self.cache.join(".run")]
            .iter()
            .any(|dir| fs::read_dir(dir).is_ok_and(|mut items| items.next().is_some()))
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Let a blocked helper settle and let outstanding leases expire before stopping the host.
            let _ = fs::write(&self.gate, b"");
            let started = Instant::now();
            while started.elapsed() < WAIT {
                if started.elapsed() > Duration::from_secs(4) && !self.has_instance_files() {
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

/// Loads the fixture images into the host's catalog as `fixture` and `fixture-user` (the same
/// image with a non-default user): `launch_configured` built their layouts under `root`.
async fn load_fixtures(channel: &Channel, root: &Path) {
    for (layout, tag) in [("oci", "fixture"), ("oci-user", "fixture-user")] {
        load_layout(channel, root, layout, tag).await;
    }
}

/// Loads the layout `root/<layout>/layout` into the catalog as `tag`.
async fn load_layout(channel: &Channel, root: &Path, layout: &str, tag: &str) {
    let archive = root.join(format!("{layout}.tar"));
    run(Command::new("tar")
        .arg("-C")
        .arg(root.join(layout).join("layout"))
        .arg("-cf")
        .arg(&archive)
        .arg("."));
    let bytes = fs::read(&archive).unwrap();
    let header = wire::load_image_request::Part::Header(wire::LoadHeader { tag: tag.into() });
    let parts = std::iter::once(header)
        .chain(
            bytes
                .chunks(1 << 20)
                .map(|chunk| wire::load_image_request::Part::Data(chunk.to_vec())),
        )
        .map(|part| wire::LoadImageRequest { part: Some(part) })
        .collect::<Vec<_>>();
    let mut client = Grpc::new(channel.clone());
    client.ready().await.unwrap();
    let mut request = Request::new(tokio_stream::iter(parts));
    request.set_timeout(WAIT);
    client
        .client_streaming::<_, wire::LoadImageRequest, wire::Image, _>(
            request,
            tonic::codegen::http::uri::PathAndQuery::from_static(
                "/nestlet.machines.v1.MachinesService/LoadImage",
            ),
            ProstCodec::default(),
        )
        .await
        .unwrap_or_else(|error| panic!("loading {tag}: {error}"));
}

/// Serves the machines API; the tests load the `fixture` image with [`load_fixtures`].
fn launch_with(
    root: &Path,
    agent: Option<&Path>,
    shell: Option<&Path>,
    guest_statistics: bool,
) -> Launcher {
    launch_configured(root, agent, shell, guest_statistics, None)
}

/// As [`launch_with`], with the keys of `extra` (an object) added to the host configuration.
fn launch_configured(
    root: &Path,
    agent: Option<&Path>,
    shell: Option<&Path>,
    guest_statistics: bool,
    extra: Option<serde_json::Value>,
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
    // The same image with a non-default user, to compare what the image's identity applies.
    let mut user = Command::new("bash");
    user.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oci/build.sh"))
        .arg(root.join("oci-user"))
        .env("NESTLET_OCI_USER", "1000:1000")
        .env_remove("NESTLET_CLI_SMOKE_SHELL");
    run(&mut user);
    // The prepared guest laid out like an install; the host finds it through `XDG_DATA_HOME`.
    let data = root.join("data");
    let guest = nestlet_runtime::install::guest_dir(&data);
    fs::create_dir_all(&guest).unwrap();
    for (name, source) in [
        (nestlet_runtime::install::KERNEL, "bzImage"),
        (nestlet_runtime::install::BOOT_IMAGE, "base.qcow2"),
    ] {
        // The host opens guest assets without following symlinks, so the layout holds copies.
        fs::copy(fixture.join(source), guest.join(name)).unwrap();
    }
    let initramfs = guest.join(nestlet_runtime::install::INITRAMFS);
    fs::copy(fixture.join("initramfs.cpio.gz"), &initramfs).unwrap();
    fs::set_permissions(&initramfs, fs::Permissions::from_mode(0o600)).unwrap();
    fs::copy(helper, guest.join("nestlet-oci-prepare")).unwrap();
    run(Command::new("bash").args(["-c", "set -euo pipefail; printf 'nestlet-oci-prepare\\n' | cpio -o -H newc | gzip -n >> initramfs.cpio.gz"]).current_dir(&guest));
    if let Some(agent) = agent {
        fs::copy(agent, guest.join("agent")).expect("copy rebuilt static guest agent");
        run(Command::new("bash")
            .args(["-c", "set -euo pipefail; printf 'agent\\n' | cpio -o -H newc | gzip -n >> initramfs.cpio.gz"])
            .current_dir(&guest));
    }
    let raw = root.join("blank.raw");
    let blank = guest.join(nestlet_runtime::install::BLANK_DISK);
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
        "socket": root.join("host.sock"),
        "lease_ms": 3000,
        "foreground_guest_statistics": guest_statistics,
        "backend": { "kind": "qemu", "qemu": qemu, "qemu_img": qemu_img },
        "cache_dir": cache,
        "mkfs_ext4": mkfs
    });
    // Image machines boot like any machine; the firmware files only have to exist.
    let (store, code, vars) = (
        root.join("store"),
        root.join("code.fd"),
        root.join("vars.fd"),
    );
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&code, b"").unwrap();
    fs::write(&vars, b"").unwrap();
    settings["store"] = json!(store);
    settings["firmware"] = json!({ "code": code, "vars_template": vars });
    settings["max_machines"] = json!(2);
    if let Some(extra) = extra {
        settings
            .as_object_mut()
            .expect("a machines host")
            .extend(extra.as_object().expect("configuration keys").clone());
    }
    fs::write(&config, serde_json::to_vec(&settings).unwrap()).unwrap();
    let entered = root.join("entered");
    let child = spawn_host(&config, &runtime, &data, &entered, &gate);
    Launcher {
        child,
        gate,
        runtime,
        cache,
        config,
        data,
        entered,
    }
}

fn spawn_host(config: &Path, runtime: &Path, data: &Path, entered: &Path, gate: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_nestlet-host"))
        .arg(config)
        .env("TMPDIR", runtime)
        .env("XDG_DATA_HOME", data)
        .env("NESTLET_SMOKE_ENTERED", entered)
        .env("NESTLET_SMOKE_GATE", gate)
        .spawn()
        .expect("launch nestlet-host")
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
