use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use crate::Platform;
use crate::test_support::stream_pair;
use nestlet_protocol::{
    TRANSITION, VERSION,
    v3::{
        self, Capability,
        control_server::{Control, ControlServer},
    },
};
use nestlet_vmm::sys::LocalStream;
use tokio::io::AsyncReadExt;
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
use tonic::{Request, Response, Status, transport::Server};

const WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
#[cfg_attr(windows, expect(dead_code))]
enum Dns {
    #[default]
    Accept,
    Reject,
    Stall,
}

struct Stub {
    negotiation: Option<v3::NegotiateResponse>,
    dns: Dns,
    negotiations: AtomicUsize,
    configured: AtomicUsize,
    runs: AtomicUsize,
    /// The mounts the guest was asked for; a path of `/denied` is refused as an escape.
    mounts: std::sync::Mutex<Vec<v3::MountFilesystemRequest>>,
    /// Makes every `Run` write output until its stream blocks, and counts the bytes written.
    flood: bool,
    flooded: Arc<AtomicUsize>,
}

impl Default for Stub {
    fn default() -> Self {
        Self {
            negotiation: Some(v3::NegotiateResponse {
                version: VERSION,
                platform: Some(v3::Platform {
                    os: v3::Os::Linux as i32,
                    arch: v3::Arch::Amd64 as i32,
                }),
                capabilities: vec![
                    Capability::WorkspaceRoot as i32,
                    Capability::Foreground as i32,
                    Capability::WorkspaceDns as i32,
                ],
            }),
            dns: Dns::Accept,
            negotiations: AtomicUsize::new(0),
            configured: AtomicUsize::new(0),
            runs: AtomicUsize::new(0),
            mounts: Default::default(),
            flood: false,
            flooded: Default::default(),
        }
    }
}

#[tonic::async_trait]
impl Control for Stub {
    type StartStream = ReceiverStream<Result<v3::ProcessEvent, Status>>;
    type RunStream = Self::StartStream;
    type ReadFileStream = ReceiverStream<Result<v3::FileData, Status>>;

    async fn read_file(
        &self,
        _: Request<v3::ReadFileRequest>,
    ) -> Result<Response<Self::ReadFileStream>, Status> {
        Err(Status::unimplemented("files"))
    }

    async fn write_file(
        &self,
        _: Request<tonic::Streaming<v3::WriteFileInput>>,
    ) -> Result<Response<v3::WriteFileResponse>, Status> {
        Err(Status::unimplemented("files"))
    }

    async fn mount_filesystem(
        &self,
        request: Request<v3::MountFilesystemRequest>,
    ) -> Result<Response<v3::MountFilesystemResponse>, Status> {
        let request = request.into_inner();
        let denied = request.path == "/denied";
        self.mounts.lock().unwrap().push(request);
        if denied {
            return Err(Status::permission_denied("the path leaves the root"));
        }
        Ok(Response::new(v3::MountFilesystemResponse {}))
    }

    async fn negotiate(
        &self,
        request: Request<v3::NegotiateRequest>,
    ) -> Result<Response<v3::NegotiateResponse>, Status> {
        assert_eq!(request.into_inner().version, VERSION);
        self.negotiations.fetch_add(1, Ordering::SeqCst);
        self.negotiation
            .clone()
            .map(Response::new)
            .ok_or_else(|| Status::unimplemented("unknown service"))
    }

    async fn configure_network(
        &self,
        request: Request<v3::ConfigureNetworkRequest>,
    ) -> Result<Response<v3::ConfigureNetworkResponse>, Status> {
        self.configured.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.into_inner().workspace_dns_ipv4, "192.0.2.53");
        match self.dns {
            Dns::Accept => Ok(Response::new(v3::ConfigureNetworkResponse {})),
            Dns::Reject => Err(Status::failed_precondition("DNS rejected")),
            Dns::Stall => std::future::pending().await,
        }
    }

    async fn configure_lan(
        &self,
        _: Request<v3::ConfigureLanRequest>,
    ) -> Result<Response<v3::LanObservation>, Status> {
        panic!("no LAN configuration expected")
    }

    async fn observe_lan(
        &self,
        _: Request<v3::ObserveLanRequest>,
    ) -> Result<Response<v3::LanObservation>, Status> {
        panic!("no LAN observation expected")
    }

    async fn start(
        &self,
        _: Request<v3::StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        panic!("no start expected")
    }

    async fn run(
        &self,
        _: Request<tonic::Streaming<v3::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let (output, events) = tokio::sync::mpsc::channel(1);
        if self.flood {
            let flooded = self.flooded.clone();
            tokio::spawn(async move {
                let frame = v3::ProcessEvent {
                    event: Some(v3::process_event::Event::Stdout(vec![0; 8192])),
                };
                while output.send(Ok(frame.clone())).await.is_ok() {
                    flooded.fetch_add(8192, Ordering::SeqCst);
                }
            });
        }
        Ok(Response::new(ReceiverStream::new(events)))
    }

    async fn stop(
        &self,
        _: Request<v3::StopRequest>,
    ) -> Result<Response<v3::StopResponse>, Status> {
        panic!("no stop expected")
    }
}

struct TestServer {
    stub: Arc<Stub>,
    quit: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    fn launch(stub: Stub) -> (LocalStream, Self) {
        let (host, guest) = stream_pair();
        let (quit, quitting) = tokio::sync::oneshot::channel();
        let stub = Arc::new(stub);
        let service = stub.clone();
        let worker = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
                let mut stream = crate::control::into_tokio(guest).unwrap();
                let mut transition = [0; TRANSITION.len()];
                stream.read_exact(&mut transition).await.unwrap();
                assert_eq!(transition, TRANSITION);
                let incoming = tokio_stream::once(Ok::<_, io::Error>(stream)).chain(tokio_stream::pending());
                tokio::select! {
                    result = Server::builder().add_service(ControlServer::from_arc(service)).serve_with_incoming(incoming) => result.unwrap(),
                    _ = quitting => {},
                }
            });
        });
        (
            host,
            Self {
                stub,
                quit: Some(quit),
                worker: Some(worker),
            },
        )
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.quit.take().unwrap().send(());
        let result = self.worker.take().unwrap().join();
        if !std::thread::panicking() {
            result.unwrap();
        }
    }
}

#[test]
fn negotiation_rejects_legacy_version_and_platform_mismatches() {
    for (mode, expected) in [
        (0, "nestlet.control.v3"),
        (1, "version mismatch"),
        (2, "platform mismatch"),
        (3, "platform mismatch"),
        (4, "platform mismatch"),
    ] {
        let mut stub = Stub::default();
        let response = stub.negotiation.as_mut().unwrap();
        match mode {
            0 => stub.negotiation = None,
            1 => response.version = VERSION - 1,
            2 => response.platform = None,
            3 => response.platform.as_mut().unwrap().arch = v3::Arch::Arm64 as i32,
            4 => response.platform.as_mut().unwrap().os = 9999,
            _ => unreachable!(),
        }
        let (host, server) = TestServer::launch(stub);
        let mut control = super::GuestControl::spawn(
            host,
            Platform::LINUX_X86_64,
            Some("192.0.2.53".parse().unwrap()),
        )
        .unwrap();
        let error = control.wait_ready(WAIT).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(server.stub.configured.load(Ordering::SeqCst), 0);
        assert!(control.connection.is_none());
        control.stop(WAIT).unwrap();
    }
}

#[test]
fn a_macos_guest_negotiates_its_platform_and_only_what_it_advertises() {
    let mut stub = Stub::default();
    let response = stub.negotiation.as_mut().unwrap();
    response.platform = Some(v3::Platform {
        os: v3::Os::Macos as i32,
        arch: v3::Arch::Arm64 as i32,
    });
    response.capabilities.clear();
    let (host, server) = TestServer::launch(stub);
    let mut control = super::GuestControl::spawn(host, Platform::MACOS_AARCH64, None).unwrap();
    control.wait_ready(WAIT).unwrap();
    assert_eq!(server.stub.negotiations.load(Ordering::SeqCst), 1);
    assert_eq!(server.stub.configured.load(Ordering::SeqCst), 0);
    control.stop(WAIT).unwrap();

    // The same guest is refused by a workspace that expects another platform.
    let mut stub = Stub::default();
    stub.negotiation.as_mut().unwrap().platform = Some(v3::Platform {
        os: v3::Os::Macos as i32,
        arch: v3::Arch::Arm64 as i32,
    });
    let (host, _server) = TestServer::launch(stub);
    let mut control = super::GuestControl::spawn(host, Platform::LINUX_AARCH64, None).unwrap();
    let error = control.wait_ready(WAIT).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("platform mismatch"), "{error}");
    control.stop(WAIT).unwrap();
}

#[cfg(unix)]
#[test]
fn dns_initialization_gates_control_and_is_not_repeated_for_foreground() {
    for mode in 0..=4 {
        let mut stub = Stub::default();
        match mode {
            0 => {
                let capabilities = &mut stub.negotiation.as_mut().unwrap().capabilities;
                capabilities.retain(|cap| *cap != Capability::WorkspaceDns as i32);
                capabilities.push(9999);
            }
            1 => stub.dns = Dns::Reject,
            2 => stub.dns = Dns::Stall,
            _ => (),
        }
        let (host, server) = TestServer::launch(stub);
        // Use the resolver declared by the alternate backend, not QEMU's DNS address.
        let backend = crate::lifecycle_tests::AlternateBackend::new(
            crate::QemuBackend::new("/bin/true".into(), "/bin/true".into()),
            false,
        );
        let resolver = crate::Backend::capabilities(&backend)
            .user_network
            .unwrap()
            .dns;
        let mut control = super::GuestControl::spawn(
            host,
            Platform::LINUX_X86_64,
            (mode != 4).then_some(resolver),
        )
        .unwrap();
        let result = control.wait_ready(if mode == 2 {
            Duration::from_millis(250)
        } else {
            WAIT
        });
        assert_eq!(result.is_ok(), mode >= 3);
        if mode == 2 {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        }
        assert_eq!(
            server.stub.configured.load(Ordering::SeqCst),
            usize::from((1..=3).contains(&mode))
        );
        if let Some(session) = &control.connection {
            for (statistics, proxy) in [(true, false), (false, true)] {
                let (_input, receiver) = tokio::sync::mpsc::channel(1);
                let status = session
                    .runtime
                    .block_on(crate::foreground::run(session, receiver, statistics, proxy))
                    .unwrap_err();
                assert_eq!(status.code(), tonic::Code::FailedPrecondition);
            }
            assert_eq!(server.stub.runs.load(Ordering::SeqCst), 0);
            for _ in 0..2 {
                let (input, receiver) = tokio::sync::mpsc::channel(1);
                drop(input);
                session
                    .runtime
                    .block_on(crate::foreground::run(session, receiver, false, false))
                    .unwrap();
            }
            assert_eq!(server.stub.runs.load(Ordering::SeqCst), 2);
        }
        assert_eq!(server.stub.negotiations.load(Ordering::SeqCst), 1);
        control.stop(WAIT).unwrap();
    }
}

#[test]
fn a_filesystem_mount_reaches_the_agent_with_its_root_tag_and_access_and_its_refusals_come_back() {
    for (capable, workspace) in [(true, true), (true, false), (false, true)] {
        let mut stub = Stub::default();
        let capabilities = &mut stub.negotiation.as_mut().unwrap().capabilities;
        if capable {
            capabilities.push(Capability::FilesystemMount as i32);
        }
        let (host, server) = TestServer::launch(stub);
        let mut control = super::GuestControl::spawn(host, Platform::LINUX_X86_64, None).unwrap();
        control.wait_ready(WAIT).unwrap();
        let session = control.connection.clone().unwrap();
        if !capable {
            // An agent without the capability is not asked.
            let error = session
                .mount_filesystem(workspace, "/data", "nstdir0", false, false)
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            assert!(server.stub.mounts.lock().unwrap().is_empty());
        } else {
            session
                .mount_filesystem(workspace, "/data", "nstdir0", true, true)
                .unwrap();
            let sent = server.stub.mounts.lock().unwrap().pop().unwrap();
            assert_eq!(
                (
                    sent.path.as_str(),
                    sent.tag.as_str(),
                    sent.read_only,
                    sent.replace_stale
                ),
                ("/data", "nstdir0", true, true)
            );
            let root = if workspace {
                v3::ProcessRoot::Workspace
            } else {
                v3::ProcessRoot::Guest
            };
            assert_eq!(sent.root, root as i32);
            // The agent's refusal keeps its kind and reason.
            let error = session
                .mount_filesystem(workspace, "/denied", "nstdir0", false, false)
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(error.to_string(), "the path leaves the root");
        }
        control.stop(WAIT).unwrap();
    }
}

#[test]
fn unread_process_output_does_not_stop_other_operations_and_stays_bounded() {
    // Every process the guest runs at once, plus as many that ended with output still unread.
    const UNREAD: usize = 64;
    let mut stub = Stub {
        flood: true,
        ..Stub::default()
    };
    stub.negotiation
        .as_mut()
        .unwrap()
        .capabilities
        .push(Capability::FilesystemMount as i32);
    let (host, server) = TestServer::launch(stub);
    let mut control = super::GuestControl::spawn(host, Platform::LINUX_X86_64, None).unwrap();
    control.wait_ready(WAIT).unwrap();
    let session = control.connection.clone().unwrap();
    let open = || {
        let (input, receiver) = tokio::sync::mpsc::channel(1);
        let output = session
            .runtime
            .block_on(crate::foreground::run(&session, receiver, false, false))
            .unwrap();
        (input, output)
    };
    // Waits until every writer is blocked: nothing more was written for a while.
    let settled = || {
        let mut before = 0;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let now = server.stub.flooded.load(Ordering::SeqCst);
            if now == before {
                return now;
            }
            before = now;
        }
    };
    let unread: Vec<_> = (0..UNREAD).map(|_| open()).collect();
    let written = settled();
    // Backpressure: an unread process is stopped by its own window of 2 MiB.
    assert!(written < UNREAD * 3 * 1024 * 1024, "{written}");

    let (_input, mut output) = open();
    session.runtime.block_on(async {
        tokio::time::timeout(WAIT, output.message())
            .await
            .expect("a new process's output never arrived")
            .unwrap()
            .expect("output");
        let mount = v3::MountFilesystemRequest::default();
        tokio::time::timeout(
            WAIT,
            v3::control_client::ControlClient::new(session.channel.clone()).mount_filesystem(mount),
        )
        .await
        .expect("a control answer never arrived")
        .unwrap();
    });
    drop(unread);
    control.stop(WAIT).unwrap();
}

#[test]
fn foreground_without_the_capability_does_not_send_run() {
    let mut stub = Stub::default();
    stub.negotiation
        .as_mut()
        .unwrap()
        .capabilities
        .retain(|cap| *cap != Capability::Foreground as i32);
    let (host, server) = TestServer::launch(stub);
    let mut control = super::GuestControl::spawn(host, Platform::LINUX_X86_64, None).unwrap();
    control.wait_ready(WAIT).unwrap();
    let session = control.connection.as_ref().unwrap();
    let (_input, receiver) = tokio::sync::mpsc::channel(1);
    let status = session
        .runtime
        .block_on(crate::foreground::run(session, receiver, false, false))
        .unwrap_err();
    assert_eq!(status.code(), tonic::Code::FailedPrecondition);
    assert_eq!(server.stub.runs.load(Ordering::SeqCst), 0);
    control.stop(WAIT).unwrap();
}

#[tokio::test]
async fn readiness_only_guest_times_out_and_disconnect_fails() {
    let (host, _guest) = stream_pair();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            super::connect(host, Platform::LINUX_X86_64)
        )
        .await
        .is_err()
    );
    let (host, guest) = stream_pair();
    drop(guest);
    assert!(
        tokio::time::timeout(WAIT, super::connect(host, Platform::LINUX_X86_64))
            .await
            .expect("disconnect hung")
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn the_macos_agent_and_the_helper_use_the_same_vsock_port() {
    assert_eq!(
        nestlet_protocol::VSOCK_CONTROL_PORT,
        nestlet_vmm::vz::CONTROL_VSOCK_PORT
    );
}
