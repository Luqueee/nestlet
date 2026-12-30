use super::*;
use crate::test_support::stream_pair;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn backend() -> Arc<dyn Backend> {
    Arc::new(crate::QemuBackend::new(
        "/bin/true".into(),
        "/bin/true".into(),
    ))
}

fn resources() -> Resources {
    let base = std::env::temp_dir().join(format!(
        "nestlet-cleanup-base-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&base, b"base").unwrap();
    let resources =
        Resources::prepare(&crate::tests::RawDisks, &base, Duration::from_secs(2)).unwrap();
    fs::remove_file(base).unwrap();
    resources
}

#[test]
fn pending_cleanup_waits_for_same_worker_before_reporting_success() {
    let resources = resources();
    let directory = resources.directory().to_owned();
    let (permit, gate) = mpsc::channel();
    let (sender, receiver) = mpsc::channel();
    let worker = thread::spawn(move || {
        let mut resources = resources;
        gate.recv().unwrap();
        let result = resources.cleanup();
        sender.send((resources, result)).unwrap();
    });
    let mut workspace = Workspace {
        machine: None,
        machine_stopped: false,
        control: None,
        guest_control: None,
        resources: None,
        cleanup: Some(receiver),
        conversion: None,
        backend: backend(),
        directory: directory.clone(),
        timeout: Duration::from_millis(20),
        cleaned: false,
        endpoints: Vec::new(),
        proxy: None,
        platform: Platform::LINUX_X86_64,
        initialize_dns: None,
        plan: None,
    };
    for _ in 0..2 {
        assert_eq!(
            workspace.stop().unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(directory.exists());
        assert!(workspace.resources.is_none());
        assert!(workspace.cleanup.is_some());
        assert!(!workspace.cleaned);
    }
    permit.send(()).unwrap();
    worker.join().unwrap();
    workspace.stop().unwrap();
    assert!(!directory.exists());
}

#[test]
fn stop_retries_after_replaced_directory_is_restored() {
    let resources = resources();
    let directory = resources.directory().to_owned();
    let saved = directory.with_extension("saved");
    fs::rename(&directory, &saved).unwrap();
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("foreign"), b"foreign").unwrap();
    let mut workspace = Workspace {
        machine: None,
        machine_stopped: false,
        control: None,
        guest_control: None,
        resources: Some(resources),
        cleanup: None,
        conversion: None,
        backend: backend(),
        directory: directory.clone(),
        timeout: Duration::from_secs(2),
        cleaned: false,
        endpoints: Vec::new(),
        proxy: None,
        platform: Platform::LINUX_X86_64,
        initialize_dns: None,
        plan: None,
    };

    assert!(workspace.stop().is_err());
    assert_eq!(fs::read(directory.join("foreign")).unwrap(), b"foreign");
    fs::remove_dir_all(&directory).unwrap();
    fs::rename(&saved, &directory).unwrap();
    workspace.stop().unwrap();
    workspace.stop().unwrap();
    assert!(!directory.exists());
}

/// Records the `argv` of every process it is asked to start.
struct TestControl(Arc<Mutex<Vec<Vec<String>>>>);

#[tonic::async_trait]
impl nestlet_protocol::v3::control_server::Control for TestControl {
    type StartStream = tokio_stream::wrappers::ReceiverStream<
        Result<nestlet_protocol::v3::ProcessEvent, tonic::Status>,
    >;
    type RunStream = Self::StartStream;
    type ReadFileStream = tokio_stream::wrappers::ReceiverStream<
        Result<nestlet_protocol::v3::FileData, tonic::Status>,
    >;

    async fn read_file(
        &self,
        _: tonic::Request<nestlet_protocol::v3::ReadFileRequest>,
    ) -> Result<tonic::Response<Self::ReadFileStream>, tonic::Status> {
        Err(tonic::Status::unimplemented("files"))
    }

    async fn write_file(
        &self,
        _: tonic::Request<tonic::Streaming<nestlet_protocol::v3::WriteFileInput>>,
    ) -> Result<tonic::Response<nestlet_protocol::v3::WriteFileResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("files"))
    }

    async fn mount_filesystem(
        &self,
        _: tonic::Request<nestlet_protocol::v3::MountFilesystemRequest>,
    ) -> Result<tonic::Response<nestlet_protocol::v3::MountFilesystemResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("mounts"))
    }

    async fn run(
        &self,
        _: tonic::Request<tonic::Streaming<nestlet_protocol::v3::RunInput>>,
    ) -> Result<tonic::Response<Self::RunStream>, tonic::Status> {
        Err(tonic::Status::unimplemented("foreground"))
    }

    async fn configure_network(
        &self,
        _: tonic::Request<nestlet_protocol::v3::ConfigureNetworkRequest>,
    ) -> Result<tonic::Response<nestlet_protocol::v3::ConfigureNetworkResponse>, tonic::Status>
    {
        Err(tonic::Status::unimplemented("DNS"))
    }

    async fn configure_lan(
        &self,
        _: tonic::Request<nestlet_protocol::v3::ConfigureLanRequest>,
    ) -> Result<tonic::Response<nestlet_protocol::v3::LanObservation>, tonic::Status> {
        Err(tonic::Status::unimplemented("LAN"))
    }

    async fn observe_lan(
        &self,
        _: tonic::Request<nestlet_protocol::v3::ObserveLanRequest>,
    ) -> Result<tonic::Response<nestlet_protocol::v3::LanObservation>, tonic::Status> {
        Err(tonic::Status::unimplemented("LAN"))
    }

    async fn start(
        &self,
        request: tonic::Request<nestlet_protocol::v3::StartRequest>,
    ) -> Result<tonic::Response<Self::StartStream>, tonic::Status> {
        self.0.lock().unwrap().push(request.into_inner().argv);
        Err(tonic::Status::unimplemented("processes"))
    }

    async fn stop(
        &self,
        _: tonic::Request<nestlet_protocol::v3::StopRequest>,
    ) -> Result<tonic::Response<nestlet_protocol::v3::StopResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("processes"))
    }

    async fn negotiate(
        &self,
        request: tonic::Request<nestlet_protocol::v3::NegotiateRequest>,
    ) -> Result<tonic::Response<nestlet_protocol::v3::NegotiateResponse>, tonic::Status> {
        assert_eq!(request.into_inner().version, nestlet_protocol::VERSION);
        Ok(tonic::Response::new(
            nestlet_protocol::v3::NegotiateResponse {
                version: nestlet_protocol::VERSION,
                platform: Some(nestlet_protocol::v3::Platform {
                    os: nestlet_protocol::v3::Os::Linux as i32,
                    arch: nestlet_protocol::v3::Arch::Amd64 as i32,
                }),
                capabilities: vec![],
            },
        ))
    }
}

/// A workspace with no VM whose control channel reaches `control`. Send on the channel and
/// join the thread to stop the fake guest.
fn workspace_with_fake_guest(
    resources: Resources,
    control: TestControl,
) -> (
    Workspace,
    tokio::sync::oneshot::Sender<()>,
    thread::JoinHandle<()>,
) {
    use tokio::io::AsyncReadExt;
    use tokio_stream::StreamExt;

    let directory = resources.directory().to_owned();
    let (host, guest) = stream_pair();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let mut guest = crate::control::into_tokio(guest).unwrap();
            let mut transition = [0; nestlet_protocol::TRANSITION.len()];
            guest.read_exact(&mut transition).await.unwrap();
            assert_eq!(transition, nestlet_protocol::TRANSITION);
            let incoming =
                tokio_stream::once(Ok::<_, io::Error>(guest)).chain(tokio_stream::pending());
            let server = tonic::transport::Server::builder()
                .add_service(nestlet_protocol::v3::control_server::ControlServer::new(
                    control,
                ))
                .serve_with_incoming(incoming);
            tokio::select! {
                result = server => result.unwrap(),
                _ = stopped => {}
            }
        });
    });
    let workspace = Workspace {
        machine: None,
        machine_stopped: false,
        control: Some(host),
        guest_control: None,
        resources: Some(resources),
        cleanup: None,
        conversion: None,
        backend: backend(),
        directory,
        timeout: Duration::from_secs(2),
        cleaned: false,
        endpoints: Vec::new(),
        proxy: None,
        platform: Platform::LINUX_X86_64,
        initialize_dns: None,
        plan: None,
    };
    (workspace, stop, server)
}

fn transition_in_caller_context() {
    let (mut workspace, stop, server) =
        workspace_with_fake_guest(resources(), TestControl(Default::default()));
    workspace.enable_control(Duration::from_secs(2)).unwrap();
    let error = workspace
        .enable_control(Duration::from_secs(2))
        .unwrap_err();
    assert_eq!(error.to_string(), "control transition already attempted");
    stop.send(()).unwrap();
    server.join().unwrap();
    let error = workspace
        .enable_control(Duration::from_secs(2))
        .unwrap_err();
    assert_eq!(error.to_string(), "control transition already attempted");
    workspace.stop().unwrap();
}

/// What `shutdown_graceful` asks the guest of a machine with these resources to run.
fn power_off_requests(resources: Resources) -> Vec<Vec<String>> {
    let started = Arc::new(Mutex::new(Vec::new()));
    let (mut workspace, stop, server) =
        workspace_with_fake_guest(resources, TestControl(started.clone()));
    workspace.enable_control(Duration::from_secs(2)).unwrap();
    // There is no VM to power off: only the request matters.
    assert!(workspace.shutdown_graceful(Duration::from_secs(2)).is_err());
    stop.send(()).unwrap();
    server.join().unwrap();
    workspace.stop().unwrap();
    started.lock().unwrap().clone()
}

#[test]
fn a_machine_that_cannot_restart_powers_off_through_the_agent() {
    assert_eq!(power_off_requests(resources()), [["/agent", "poweroff"]]);
}

// `/bin/true` stands in for qemu-img, and as the disk and firmware files.
#[cfg(target_os = "linux")]
#[test]
fn a_system_disk_powers_off_through_its_init() {
    let file = std::path::Path::new("/bin/true");
    let backend =
        crate::QemuBackend::new(file.into(), file.into()).with_firmware(crate::Firmware {
            code: file.into(),
            vars_template: file.into(),
        });
    let resources =
        Resources::prepare_system(&backend, file, None, Duration::from_secs(2)).unwrap();
    assert_eq!(
        power_off_requests(resources),
        [["/bin/systemctl", "poweroff"]]
    );
}

#[test]
fn control_transition_without_caller_runtime() {
    transition_in_caller_context();
}

#[tokio::test]
async fn control_transition_inside_caller_runtime() {
    transition_in_caller_context();
}

#[test]
fn control_deadline_consumes_readiness_only_channel() {
    let resources = resources();
    let directory = resources.directory().to_owned();
    let (host, _guest) = stream_pair();
    let mut workspace = Workspace {
        machine: None,
        machine_stopped: false,
        control: Some(host),
        guest_control: None,
        resources: Some(resources),
        cleanup: None,
        conversion: None,
        backend: backend(),
        directory,
        timeout: Duration::from_secs(2),
        cleaned: false,
        endpoints: Vec::new(),
        proxy: None,
        platform: Platform::LINUX_X86_64,
        initialize_dns: None,
        plan: None,
    };
    let error = workspace
        .enable_control(Duration::from_millis(100))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(workspace.enable_control(Duration::from_secs(1)).is_err());
    assert!(
        workspace
            .spawn(
                crate::ProcessRequest {
                    argv: vec!["true".into()],
                    cwd: "/".into(),
                    env: vec![],
                    use_proxy: false
                },
                crate::LogMode::Ignore,
                Duration::from_secs(1),
            )
            .is_err()
    );
    assert!(
        workspace
            .spawn_workspace(
                crate::WorkspaceProcessRequest {
                    argv: vec!["true".into()],
                    cwd: None,
                    env: vec![],
                    user: None,
                    use_proxy: false
                },
                crate::LogMode::Ignore,
                Duration::from_secs(1),
            )
            .is_err()
    );
    workspace.stop().unwrap();
}

#[test]
fn retention_closes_listener_without_removing_owned_directory() {
    let mut resources = resources();
    let directory = resources.directory().to_owned();
    let socket = resources.socket_path();
    LocalStream::connect(&socket).unwrap();
    resources.retain_directory();
    assert!(resources.listener().is_none());
    drop(resources);
    assert!(directory.exists());
    fs::remove_dir_all(directory).unwrap();
}
