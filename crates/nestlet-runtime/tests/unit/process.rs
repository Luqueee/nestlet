use std::collections::HashMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use super::{ExitStatus, LogMode, ProcessOutcome, ProcessRequest};
use crate::control::GuestControl;
use nestlet_protocol::v1::{
    self,
    control_server::{Control, ControlServer},
    process_event::Event,
};
use tokio::io::AsyncReadExt;
use tokio_stream::StreamExt;
use tonic::{Request, Response, Status};

const TIMEOUT: Duration = Duration::from_secs(3);
type Sender = tokio::sync::mpsc::Sender<Result<v1::ProcessEvent, Status>>;
#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<v1::StartRequest>>,
    running: Mutex<HashMap<u64, Sender>>,
    stopped: Mutex<Vec<u64>>,
    slow_stop: Mutex<Vec<u64>>,
    secret_stops: Mutex<HashMap<u64, String>>,
    stalled_headers: std::sync::atomic::AtomicUsize,
    cancelled_headers: std::sync::atomic::AtomicUsize,
    stalled_events: std::sync::atomic::AtomicUsize,
    cancelled_events: std::sync::atomic::AtomicUsize,
    next: std::sync::atomic::AtomicU64,
}
fn event(event: Event) -> v1::ProcessEvent {
    v1::ProcessEvent { event: Some(event) }
}
struct HeaderCancellation(Arc<Fake>);
impl Drop for HeaderCancellation {
    fn drop(&mut self) {
        self.0
            .cancelled_headers
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}
struct TestControl(Arc<Fake>);
#[tonic::async_trait]
impl Control for TestControl {
    type StartStream = tokio_stream::wrappers::ReceiverStream<Result<v1::ProcessEvent, Status>>;
    async fn negotiate(
        &self,
        _: Request<v1::NegotiateRequest>,
    ) -> Result<Response<v1::NegotiateResponse>, Status> {
        Ok(Response::new(v1::NegotiateResponse {
            version: nestlet_protocol::VERSION,
        }))
    }
    async fn start(
        &self,
        request: Request<v1::StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        let request = request.into_inner();
        let command = request.argv[0].clone();
        let secret = "useful diagnostic: unique-password :end".to_string();
        self.0.calls.lock().unwrap().push(request);
        if command == "secret-rejection" {
            return Err(Status::invalid_argument(secret));
        }
        if command == "bad" {
            return Err(Status::invalid_argument(
                "executable or directory unavailable",
            ));
        }
        if command == "uncertain-start" {
            return Err(Status::unavailable("workload exec uncertain"));
        }
        if command == "eof-before-start" || command == "output-before-start" {
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            if command == "output-before-start" {
                tx.send(Ok(event(Event::Stdout(b"helper output".to_vec()))))
                    .await
                    .unwrap();
            }
            return Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
                rx,
            )));
        }
        if command == "no-headers" {
            self.0
                .stalled_headers
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _guard = HeaderCancellation(self.0.clone());
            std::future::pending::<()>().await;
            unreachable!();
        }
        if command == "no-events" {
            self.0
                .stalled_events
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            let fake = self.0.clone();
            tokio::spawn(async move {
                tx.closed().await;
                fake.cancelled_events
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
            return Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
                rx,
            )));
        }
        let id = self
            .0
            .next
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        if command == "secret-stop" {
            self.0
                .secret_stops
                .lock()
                .unwrap()
                .insert(id, secret.clone());
        }
        if command == "slow-stop" {
            self.0.slow_stop.lock().unwrap().push(id);
        }
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tx.send(Ok(event(Event::Started(v1::Started { id }))))
            .await
            .unwrap();
        match command.as_str() {
            "bytes" => {
                tx.send(Ok(event(Event::Stdout(vec![0xff, 0xe2]))))
                    .await
                    .unwrap();
                tx.send(Ok(event(Event::Stderr(vec![0, 0xfe]))))
                    .await
                    .unwrap();
                tx.send(Ok(event(Event::Stdout(vec![0x82, 0xac]))))
                    .await
                    .unwrap();
                tx.send(Ok(event(Event::Exited(v1::Exited {
                    outcome: Some(v1::exited::Outcome::Code(7)),
                }))))
                .await
                .unwrap();
            }
            "incomplete" => {
                tx.send(Ok(event(Event::OutputFailure(
                    "pipe drain timed out".into(),
                ))))
                .await
                .unwrap();
            }
            "secret-output-failure" => {
                tx.send(Ok(event(Event::OutputFailure(secret))))
                    .await
                    .unwrap();
            }
            "secret-stream-error" => {
                tx.send(Err(Status::internal(secret))).await.unwrap();
            }
            "disconnect" => {}
            _ => {
                self.0.running.lock().unwrap().insert(id, tx);
            }
        }
        Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
            rx,
        )))
    }
    async fn stop(
        &self,
        request: Request<v1::StopRequest>,
    ) -> Result<Response<v1::StopResponse>, Status> {
        let id = request.into_inner().id;
        if let Some(secret) = self.0.secret_stops.lock().unwrap().remove(&id) {
            return Err(Status::internal(secret));
        }
        let slow = self.0.slow_stop.lock().unwrap().contains(&id);
        if slow {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        self.0.stopped.lock().unwrap().push(id);
        let sender = self.0.running.lock().unwrap().remove(&id);
        if let Some(tx) = sender {
            let _ = tx
                .send(Ok(event(Event::Exited(v1::Exited {
                    outcome: Some(v1::exited::Outcome::Signal(15)),
                }))))
                .await;
            Ok(Response::new(v1::StopResponse { confirmed: true }))
        } else {
            Ok(Response::new(v1::StopResponse { confirmed: false }))
        }
    }
}
fn setup() -> (
    GuestControl,
    Arc<Fake>,
    (
        std::thread::JoinHandle<()>,
        tokio::sync::oneshot::Sender<()>,
    ),
) {
    setup_with_workspace(false)
}

fn setup_with_workspace(
    workspace: bool,
) -> (
    GuestControl,
    Arc<Fake>,
    (
        std::thread::JoinHandle<()>,
        tokio::sync::oneshot::Sender<()>,
    ),
) {
    let (host, guest) = UnixStream::pair().unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let fake = Arc::new(Fake::default());
    let server = fake.clone();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            guest.set_nonblocking(true).unwrap();
            let mut guest = tokio::net::UnixStream::from_std(guest).unwrap();
            let mut transition = [0; nestlet_protocol::TRANSITION.len()];
            guest.read_exact(&mut transition).await.unwrap();
            assert_eq!(transition, nestlet_protocol::TRANSITION);
            let incoming =
                tokio_stream::once(Ok::<_, io::Error>(guest)).chain(tokio_stream::pending());
            let _ = tonic::transport::Server::builder()
                .add_service(ControlServer::new(TestControl(server)))
                .add_optional_service(workspace.then(|| {
                    nestlet_protocol::v2::control_server::ControlServer::new(WorkspaceControl)
                }))
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = stop_rx.await;
                })
                .await;
        });
    });
    let mut control = GuestControl::spawn(host, false).unwrap();
    control.wait_ready(TIMEOUT).unwrap();
    (control, fake, (thread, stop_tx))
}
fn request(command: &str) -> ProcessRequest {
    ProcessRequest {
        argv: vec![command.into(), "arg".into()],
        cwd: "/work".into(),
        env: vec![("K".into(), "V".into())],
        use_proxy: false,
    }
}
fn finish(
    mut control: GuestControl,
    thread: (
        std::thread::JoinHandle<()>,
        tokio::sync::oneshot::Sender<()>,
    ),
) {
    control.stop(TIMEOUT).unwrap();
    drop(control);
    let _ = thread.1.send(());
    thread.0.join().unwrap();
}
struct WorkspaceControl;

#[tonic::async_trait]
impl nestlet_protocol::v2::control_server::Control for WorkspaceControl {
    type StartStream =
        tokio_stream::wrappers::ReceiverStream<Result<nestlet_protocol::v2::ProcessEvent, Status>>;
    type RunStream = Self::StartStream;

    async fn run(
        &self,
        _: Request<tonic::Streaming<nestlet_protocol::v2::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        Err(Status::unimplemented("foreground execution"))
    }

    async fn negotiate(
        &self,
        _: Request<nestlet_protocol::v2::NegotiateRequest>,
    ) -> Result<Response<nestlet_protocol::v2::NegotiateResponse>, Status> {
        Ok(Response::new(nestlet_protocol::v2::NegotiateResponse {
            version: 2,
            proxy_env: true,
            initialize_dns: true,
            foreground: false,
            guest_statistics: false,
        }))
    }

    async fn initialize_dns(
        &self,
        _: Request<nestlet_protocol::v2::InitializeDnsRequest>,
    ) -> Result<Response<nestlet_protocol::v2::InitializeDnsResponse>, Status> {
        Ok(Response::new(
            nestlet_protocol::v2::InitializeDnsResponse {},
        ))
    }

    async fn start(
        &self,
        request: Request<nestlet_protocol::v2::StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        use nestlet_protocol::v2::{self, process_event::Event};
        let command = request.into_inner().argv.remove(0);
        if command == "uncertain" {
            return Err(Status::unavailable("workload exec uncertain"));
        }
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        match command.as_str() {
            "eof" => {}
            "no-event" => {
                tokio::spawn(async move { tx.closed().await });
            }
            "success" => {
                tx.send(Ok(v2::ProcessEvent {
                    event: Some(Event::Started(v2::Started { id: 1 })),
                }))
                .await
                .unwrap();
                tx.send(Ok(v2::ProcessEvent {
                    event: Some(Event::Exited(v2::Exited {
                        outcome: Some(v2::exited::Outcome::Code(0)),
                    })),
                }))
                .await
                .unwrap();
            }
            other => panic!("unexpected command {other}"),
        }
        Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
            rx,
        )))
    }

    async fn stop(
        &self,
        _: Request<nestlet_protocol::v2::StopRequest>,
    ) -> Result<Response<nestlet_protocol::v2::StopResponse>, Status> {
        panic!("no stop is expected for an unacknowledged or exited process")
    }
}

#[test]
fn workspace_start_requires_a_v2_started_acknowledgement() {
    let (control, fake, thread) = setup_with_workspace(true);
    let start = |command: &str, timeout| {
        super::start_workspace_with_proxy(
            &control,
            super::WorkspaceProcessRequest {
                argv: vec![command.into()],
                cwd: None,
                env: vec![],
                user: None,
                use_proxy: false,
            },
            None,
            LogMode::Ignore,
            timeout,
        )
    };
    for command in ["uncertain", "eof", "no-event"] {
        let error = start(command, Duration::from_millis(100))
            .err()
            .expect("unconfirmed workspace execution returned a process handle");
        assert!(
            error.to_string().contains("uncertain"),
            "{command}: {error}"
        );
        assert_eq!(
            start("success", TIMEOUT).unwrap().wait(),
            ProcessOutcome::Exited(ExitStatus::Code(0))
        );
    }
    assert!(fake.calls.lock().unwrap().is_empty());
    assert!(fake.stopped.lock().unwrap().is_empty());
    finish(control, thread);
}

struct OldWorkspaceControl(Arc<std::sync::atomic::AtomicUsize>);

#[tonic::async_trait]
impl nestlet_protocol::v2::control_server::Control for OldWorkspaceControl {
    type StartStream =
        tokio_stream::wrappers::ReceiverStream<Result<nestlet_protocol::v2::ProcessEvent, Status>>;
    type RunStream = Self::StartStream;

    async fn run(
        &self,
        _: Request<tonic::Streaming<nestlet_protocol::v2::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        Err(Status::unimplemented("foreground execution"))
    }

    async fn negotiate(
        &self,
        _: Request<nestlet_protocol::v2::NegotiateRequest>,
    ) -> Result<Response<nestlet_protocol::v2::NegotiateResponse>, Status> {
        Ok(Response::new(nestlet_protocol::v2::NegotiateResponse {
            version: 2,
            proxy_env: false,
            initialize_dns: false,
            foreground: false,
            guest_statistics: false,
        }))
    }

    async fn initialize_dns(
        &self,
        _: Request<nestlet_protocol::v2::InitializeDnsRequest>,
    ) -> Result<Response<nestlet_protocol::v2::InitializeDnsResponse>, Status> {
        Err(Status::unimplemented("DNS"))
    }

    async fn start(
        &self,
        _: Request<nestlet_protocol::v2::StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(Status::internal("unexpected start"))
    }

    async fn stop(
        &self,
        _: Request<nestlet_protocol::v2::StopRequest>,
    ) -> Result<Response<nestlet_protocol::v2::StopResponse>, Status> {
        Err(Status::internal("unexpected stop"))
    }
}

#[test]
fn old_v2_guest_rejects_proxy_defaults_before_start() {
    let (host, guest) = UnixStream::pair().unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = starts.clone();
    let fake = Arc::new(Fake::default());
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            guest.set_nonblocking(true).unwrap();
            let mut guest = tokio::net::UnixStream::from_std(guest).unwrap();
            let mut transition = [0; nestlet_protocol::TRANSITION.len()];
            guest.read_exact(&mut transition).await.unwrap();
            let incoming =
                tokio_stream::once(Ok::<_, io::Error>(guest)).chain(tokio_stream::pending());
            let _ = tonic::transport::Server::builder()
                .add_service(ControlServer::new(TestControl(fake)))
                .add_service(nestlet_protocol::v2::control_server::ControlServer::new(
                    OldWorkspaceControl(count),
                ))
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = stop_rx.await;
                })
                .await;
        });
    });
    let mut control = GuestControl::spawn(host, false).unwrap();
    control.wait_ready(TIMEOUT).unwrap();
    let proxy = crate::ProxyConfig {
        http: Some("automatic".into()),
        https: None,
        no_proxy: None,
    };
    let result = super::start_workspace_with_proxy(
        &control,
        super::WorkspaceProcessRequest {
            argv: vec!["/process".into()],
            cwd: None,
            env: vec![],
            user: None,
            use_proxy: true,
        },
        Some(&proxy),
        LogMode::Ignore,
        TIMEOUT,
    );
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("old v2 guest accepted proxy defaults"),
    };
    assert!(
        error
            .to_string()
            .contains("start rejected: FailedPrecondition"),
        "{error}"
    );
    let explicit = super::start_workspace_with_proxy(
        &control,
        super::WorkspaceProcessRequest {
            argv: vec!["/process".into()],
            cwd: None,
            env: vec![("HTTP_PROXY".into(), "explicit".into())],
            user: None,
            use_proxy: false,
        },
        None,
        LogMode::Ignore,
        TIMEOUT,
    );
    assert!(
        matches!(explicit, Err(error) if error.to_string().contains("start rejected: FailedPrecondition"))
    );
    assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), 0);
    finish(control, (thread, stop_tx));
}

#[test]
fn workspace_request_rejects_v1_only_guest_without_starting_process() {
    let (control, fake, thread) = setup();
    let result = super::start_workspace_with_proxy(
        &control,
        super::WorkspaceProcessRequest {
            argv: vec!["/process".into()],
            cwd: None,
            env: vec![],
            user: None,
            use_proxy: false,
        },
        None,
        LogMode::Ignore,
        TIMEOUT,
    );
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("v1 guest accepted workspace request"),
    };
    assert!(
        error
            .to_string()
            .contains("guest does not support workspace execution"),
        "{error}"
    );
    assert!(fake.calls.lock().unwrap().is_empty());
    finish(control, thread);
}

#[test]
fn proxy_environment_reaches_agent_with_explicit_precedence() {
    let (control, fake, thread) = setup();
    let proxy = crate::ProxyConfig {
        http: Some("http://user:secret@10.0.2.2:3128".into()),
        https: Some("https-proxy".into()),
        no_proxy: Some("localhost,.example".into()),
    };
    type Case<'a> = (
        bool,
        Option<&'a crate::ProxyConfig>,
        Vec<(&'a str, &'a str)>,
        Vec<(&'a str, &'a str)>,
    );
    let cases: Vec<Case<'_>> = vec![
        (false, Some(&proxy), vec![("K", "V")], vec![("K", "V")]),
        (true, None, vec![("K", "V")], vec![("K", "V")]),
        (
            true,
            Some(&proxy),
            vec![("K", "V")],
            vec![
                ("K", "V"),
                ("HTTP_PROXY", "http://user:secret@10.0.2.2:3128"),
                ("http_proxy", "http://user:secret@10.0.2.2:3128"),
                ("HTTPS_PROXY", "https-proxy"),
                ("https_proxy", "https-proxy"),
                ("NO_PROXY", "localhost,.example"),
                ("no_proxy", "localhost,.example"),
            ],
        ),
        (
            true,
            Some(&proxy),
            vec![
                ("http_proxy", ""),
                ("HTTP_PROXY", "override"),
                ("http_proxy", "last"),
                ("HtTpS_PrOxY", "mixed"),
                ("NO_PROXY", "explicit"),
                ("other", "kept"),
            ],
            vec![
                ("http_proxy", ""),
                ("HTTP_PROXY", "override"),
                ("http_proxy", "last"),
                ("HtTpS_PrOxY", "mixed"),
                ("NO_PROXY", "explicit"),
                ("other", "kept"),
            ],
        ),
        (
            true,
            Some(&proxy),
            vec![("HTTP_PROXY", "upper"), ("no_proxy", "lower")],
            vec![
                ("HTTP_PROXY", "upper"),
                ("no_proxy", "lower"),
                ("HTTPS_PROXY", "https-proxy"),
                ("https_proxy", "https-proxy"),
            ],
        ),
    ];
    for (enabled, settings, entries, expected) in cases {
        let mut req = request("bytes");
        req.use_proxy = enabled;
        req.env = entries
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        let process =
            super::start_with_proxy(&control, req, settings, LogMode::Ignore, TIMEOUT).unwrap();
        assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(7)));
        let calls = fake.calls.lock().unwrap();
        let actual: Vec<_> = calls
            .last()
            .unwrap()
            .env
            .iter()
            .map(|e| (e.key.as_str(), e.value.as_str()))
            .collect();
        assert_eq!(actual, expected);
    }
    let partial = crate::ProxyConfig {
        http: Some(String::new()),
        https: None,
        no_proxy: None,
    };
    let mut req = request("bytes");
    req.use_proxy = true;
    super::start_with_proxy(&control, req, Some(&partial), LogMode::Ignore, TIMEOUT)
        .unwrap()
        .wait();
    let calls = fake.calls.lock().unwrap();
    let actual: Vec<_> = calls
        .last()
        .unwrap()
        .env
        .iter()
        .map(|e| (e.key.as_str(), e.value.as_str()))
        .collect();
    assert_eq!(actual, [("K", "V"), ("HTTP_PROXY", ""), ("http_proxy", "")]);
    drop(calls);
    finish(control, thread);
}

#[test]
fn proxy_secrets_are_redacted_from_debug_and_guest_diagnostics() {
    let secret = "http://user:\"unique-password\"@host:3128";
    let proxy = crate::ProxyConfig {
        http: Some(secret.into()),
        ..Default::default()
    };
    let mut req = request("secret-rejection");
    req.use_proxy = true;
    req.env.push(("other".into(), secret.into()));
    assert!(!format!("{proxy:?} {req:?}").contains(secret));
    let (control, _, thread) = setup();
    let error = super::start_with_proxy(&control, req, Some(&proxy), LogMode::Ignore, TIMEOUT)
        .err()
        .unwrap();
    assert!(!format!("{error:?} {error}").contains("unique-password"));
    assert!(error.to_string().contains("start rejected"));
    assert!(error.to_string().contains("InvalidArgument"));
    assert!(error.to_string().contains("diagnostic suppressed"));
    for command in ["secret-output-failure", "secret-stream-error"] {
        let mut req = request(command);
        req.use_proxy = true;
        let result = super::start_with_proxy(&control, req, Some(&proxy), LogMode::Ignore, TIMEOUT)
            .unwrap()
            .wait();
        let text = format!("{result:?}");
        assert!(!text.contains("unique-password"));
        assert!(text.contains("diagnostic suppressed"));
        assert!(text.contains(if command == "secret-stream-error" {
            "Internal"
        } else {
            "OutputFailure"
        }));
    }
    let mut req = request("secret-stop");
    req.use_proxy = true;
    let process =
        super::start_with_proxy(&control, req, Some(&proxy), LogMode::Ignore, TIMEOUT).unwrap();
    let error = process.stop(TIMEOUT).unwrap_err();
    assert!(!format!("{error:?} {error}").contains("unique-password"));
    assert!(error.to_string().contains("termination uncertain"));
    assert!(error.to_string().contains("Internal"));
    assert!(error.to_string().contains("diagnostic suppressed"));
    drop(process);
    let mut req = request("secret-rejection");
    req.env.push(("http_proxy".into(), secret.into()));
    let error = super::start_with_proxy(&control, req, None, LogMode::Ignore, TIMEOUT)
        .err()
        .unwrap();
    assert!(!format!("{error:?} {error}").contains("unique-password"));
    assert!(error.to_string().contains("diagnostic suppressed"));
    let req = request("secret-rejection");
    let error = super::start_with_proxy(&control, req, None, LogMode::Ignore, TIMEOUT)
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("useful diagnostic: unique-password :end")
    );
    let mut req = request("secret-rejection");
    req.env.push(("HTTPS_PROXY".into(), "".into()));
    let error = super::start_with_proxy(&control, req, None, LogMode::Ignore, TIMEOUT)
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("useful diagnostic: unique-password :end")
    );
    finish(control, thread);
}

#[test]
fn default_inherits_host_streams() {
    const CHILD: &str = "NESTLET_TEST_INHERIT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let (control, _, thread) = setup();
        assert_eq!(
            super::start(&control, request("bytes"), LogMode::default(), TIMEOUT)
                .unwrap()
                .wait(),
            ProcessOutcome::Exited(ExitStatus::Code(7))
        );
        finish(control, thread);
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process::tests::default_inherits_host_streams",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        output
            .stdout
            .windows(4)
            .any(|chunk| chunk == [0xff, 0xe2, 0x82, 0xac])
    );
    assert!(output.stderr.windows(2).any(|chunk| chunk == [0, 0xfe]));
}

#[test]
fn start_deadlines_cancel_stalled_headers_and_first_event_without_leaking_slots() {
    use std::sync::atomic::Ordering;
    let (control, fake, thread) = setup();
    for command in ["no-headers", "no-events"] {
        for _ in 0..40 {
            let error = super::start(
                &control,
                request(command),
                LogMode::Ignore,
                Duration::from_millis(20),
            )
            .err()
            .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
            assert!(error.to_string().contains("uncertain"));
        }
    }
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let header_count = fake.stalled_headers.load(Ordering::SeqCst);
        let event_count = fake.stalled_events.load(Ordering::SeqCst);
        if control.processes.load(Ordering::Acquire) == 0
            && header_count > 0
            && event_count > 0
            && fake.cancelled_headers.load(Ordering::SeqCst) == header_count
            && fake.cancelled_events.load(Ordering::SeqCst) == event_count
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "start calls or observation slots remain live"
        );
        std::thread::yield_now();
    }
    let process = super::start(&control, request("bytes"), LogMode::Ignore, TIMEOUT).unwrap();
    assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(7)));
    finish(control, thread);
}

#[test]
fn missing_or_lost_start_acknowledgement_is_uncertain() {
    let (control, fake, thread) = setup();
    for command in ["uncertain-start", "eof-before-start", "output-before-start"] {
        let error = super::start(&control, request(command), LogMode::Ignore, TIMEOUT)
            .err()
            .expect("unconfirmed execution returned a process handle");
        assert!(error.to_string().contains("uncertain"), "{error}");
    }
    assert!(fake.stopped.lock().unwrap().is_empty());
    assert_eq!(
        super::start(&control, request("bytes"), LogMode::Ignore, TIMEOUT)
            .unwrap()
            .wait(),
        ProcessOutcome::Exited(ExitStatus::Code(7))
    );
    finish(control, thread);
}

#[test]
fn stop_timeout_does_not_confirm_termination() {
    let (control, _, thread) = setup();
    let process = super::start(&control, request("slow-stop"), LogMode::Ignore, TIMEOUT).unwrap();
    let error = process.stop(Duration::from_millis(30)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    drop(process);
    finish(control, thread);
}

#[test]
fn callbacks_preserve_first_binary_bytes_and_explicit_context() {
    let (control, fake, thread) = setup();
    let out = Arc::new(Mutex::new(Vec::new()));
    let err = Arc::new(Mutex::new(Vec::new()));
    let a = out.clone();
    let b = err.clone();
    let process = super::start(
        &control,
        request("bytes"),
        LogMode::Callbacks {
            stdout: Box::new(move |bytes| {
                a.lock().unwrap().extend_from_slice(bytes);
                Ok(())
            }),
            stderr: Box::new(move |bytes| {
                b.lock().unwrap().extend_from_slice(bytes);
                Ok(())
            }),
        },
        TIMEOUT,
    )
    .unwrap();
    assert_eq!(process.wait(), ProcessOutcome::Exited(ExitStatus::Code(7)));
    assert_eq!(*out.lock().unwrap(), [0xff, 0xe2, 0x82, 0xac]);
    assert_eq!(*err.lock().unwrap(), [0, 0xfe]);
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls[0].argv, ["bytes", "arg"]);
    assert_eq!(calls[0].cwd, "/work");
    assert_eq!(calls[0].env[0].key, "K");
    assert_eq!(calls[0].env[0].value, "V");
    assert!(!calls[0].ignore_output);
    drop(calls);
    finish(control, thread);
}
#[test]
fn independent_stop_ignore_and_incomplete_results() {
    let (control, fake, thread) = setup();
    let one = super::start(&control, request("one"), LogMode::Ignore, TIMEOUT).unwrap();
    let two = super::start(&control, request("two"), LogMode::Ignore, TIMEOUT).unwrap();
    assert_ne!(one.id(), two.id());
    assert!(one.stop(TIMEOUT).unwrap());
    assert_eq!(one.wait(), ProcessOutcome::Exited(ExitStatus::Signal(15)));
    assert!(fake.running.lock().unwrap().contains_key(&two.id()));
    assert!(two.stop(TIMEOUT).unwrap());
    assert_eq!(two.wait(), ProcessOutcome::Exited(ExitStatus::Signal(15)));
    assert!(fake.calls.lock().unwrap().iter().all(|c| c.ignore_output));
    assert_eq!(
        super::start(&control, request("incomplete"), LogMode::Ignore, TIMEOUT)
            .unwrap()
            .wait(),
        ProcessOutcome::OutputFailure("pipe drain timed out".into())
    );
    assert!(matches!(
        super::start(&control, request("disconnect"), LogMode::Ignore, TIMEOUT)
            .unwrap()
            .wait(),
        ProcessOutcome::Uncertain(_)
    ));
    assert!(
        super::start(&control, request("bad"), LogMode::Ignore, TIMEOUT)
            .err()
            .unwrap()
            .to_string()
            .contains("unavailable")
    );
    finish(control, thread);
}
#[test]
fn sink_failure_and_abandoned_handle_request_stop() {
    let (control, fake, thread) = setup();
    let failed = super::start(
        &control,
        request("bytes"),
        LogMode::Callbacks {
            stdout: Box::new(|_| Err(io::Error::other("sink broken"))),
            stderr: Box::new(|_| Ok(())),
        },
        TIMEOUT,
    )
    .unwrap();
    let failed_id = failed.id();
    assert!(
        matches!(failed.wait(), ProcessOutcome::OutputFailure(message) if message.contains("sink broken"))
    );
    let abandoned = super::start(&control, request("long"), LogMode::Ignore, TIMEOUT).unwrap();
    let abandoned_id = abandoned.id();
    drop(abandoned);
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let stops = fake.stopped.lock().unwrap();
        if stops.contains(&failed_id) && stops.contains(&abandoned_id) {
            break;
        }
        drop(stops);
        assert!(
            std::time::Instant::now() < deadline,
            "stop requests not received"
        );
        std::thread::yield_now();
    }
    finish(control, thread);
}

#[test]
fn observation_slots_are_bounded() {
    let (control, _fake, thread) = setup();
    let mut processes = Vec::new();
    for _ in 0..32 {
        processes.push(super::start(&control, request("long"), LogMode::Ignore, TIMEOUT).unwrap());
    }
    assert!(
        super::start(&control, request("long"), LogMode::Ignore, TIMEOUT)
            .err()
            .unwrap()
            .to_string()
            .contains("limit")
    );
    for process in &processes {
        assert!(process.stop(TIMEOUT).unwrap());
    }
    for process in processes {
        assert!(matches!(process.wait(), ProcessOutcome::Exited(_)));
    }
    finish(control, thread);
}

#[test]
fn slow_callback_does_not_block_stop_or_other_processes() {
    let (control, _fake, thread) = setup();
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let first = super::start(
        &control,
        request("bytes"),
        LogMode::Callbacks {
            stdout: Box::new(move |_| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            }),
            stderr: Box::new(|_| Ok(())),
        },
        TIMEOUT,
    )
    .unwrap();
    entered_rx.recv_timeout(TIMEOUT).unwrap();
    let second = super::start(&control, request("other"), LogMode::Ignore, TIMEOUT).unwrap();
    assert!(second.stop(TIMEOUT).unwrap());
    assert_eq!(
        second.wait(),
        ProcessOutcome::Exited(ExitStatus::Signal(15))
    );
    drop(first);
    release_tx.send(()).unwrap();
    finish(control, thread);
}

fn run_command(
    control: &GuestControl,
    command: &str,
    options: crate::RunOptions,
) -> Result<crate::Output, crate::RunError> {
    crate::run::run_with(
        |logs| super::start(control, request(command), logs, TIMEOUT),
        &options,
    )
}

#[test]
fn run_captures_exit_status_and_exact_bytes_per_stream() {
    let (control, _, thread) = setup();
    let output = run_command(&control, "bytes", Default::default()).unwrap();
    assert_eq!(output.status, ExitStatus::Code(7));
    assert_eq!(output.stdout, [0xff, 0xe2, 0x82, 0xac]);
    assert_eq!(output.stderr, [0, 0xfe]);
    finish(control, thread);
}

#[test]
fn run_output_limit_is_per_stream_and_exact() {
    let (control, fake, thread) = setup();
    let limit = |max_output_bytes| crate::RunOptions {
        max_output_bytes,
        ..Default::default()
    };
    // stdout holds 4 bytes in two chunks and stderr 2: a limit of 4 fits both.
    assert!(run_command(&control, "bytes", limit(4)).is_ok());
    for max in [3, 1] {
        let error = run_command(&control, "bytes", limit(max)).unwrap_err();
        assert!(
            matches!(error, crate::RunError::OutputLimit),
            "{max}: {error}"
        );
    }
    // The refused sink makes the runtime ask the guest to stop that execution.
    let deadline = std::time::Instant::now() + TIMEOUT;
    while fake.stopped.lock().unwrap().len() < 2 {
        assert!(std::time::Instant::now() < deadline, "no stop requested");
        std::thread::sleep(Duration::from_millis(5));
    }
    finish(control, thread);
}

#[test]
fn run_reports_incomplete_uncertain_and_unstarted_commands_as_errors() {
    let (control, _, thread) = setup();
    assert!(matches!(
        run_command(&control, "incomplete", Default::default()),
        Err(crate::RunError::OutputFailure(m)) if m == "pipe drain timed out"
    ));
    assert!(matches!(
        run_command(&control, "disconnect", Default::default()),
        Err(crate::RunError::Uncertain(_))
    ));
    assert!(matches!(
        run_command(&control, "bad", Default::default()),
        Err(crate::RunError::Spawn(_))
    ));
    finish(control, thread);
}

#[test]
fn run_deadline_requests_stop_and_reports_whether_it_was_confirmed() {
    let (control, fake, thread) = setup();
    let short = || crate::RunOptions {
        timeout: Duration::from_millis(50),
        ..Default::default()
    };
    // "long" is stoppable: the guest confirms the stop.
    assert!(matches!(
        run_command(&control, "long", short()),
        Err(crate::RunError::Timeout { terminated: true })
    ));
    assert_eq!(fake.stopped.lock().unwrap().len(), 1);
    // "secret-stop" fails its stop request: no confirmation is claimed.
    assert!(matches!(
        run_command(&control, "secret-stop", short()),
        Err(crate::RunError::Timeout { terminated: false })
    ));
    finish(control, thread);
}

#[test]
fn run_options_debug_hides_environment_values() {
    let options = crate::RunOptions {
        env: vec![("TOKEN".into(), "unique-secret-value".into())],
        ..Default::default()
    };
    assert!(!format!("{options:?}").contains("unique-secret-value"));
}
