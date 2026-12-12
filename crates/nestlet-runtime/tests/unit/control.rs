use std::io;
use std::time::Duration;

use nestlet_protocol::{
    TRANSITION, VERSION,
    v1::{
        NegotiateRequest, NegotiateResponse,
        control_server::{Control, ControlServer},
    },
};
use tokio::io::AsyncReadExt;
use tokio_stream::StreamExt;
use tonic::{Request, Response, Status, transport::Server};

struct TestControl(u32);
#[tonic::async_trait]
impl Control for TestControl {
    async fn negotiate(
        &self,
        _: Request<NegotiateRequest>,
    ) -> Result<Response<NegotiateResponse>, Status> {
        Ok(Response::new(NegotiateResponse { version: self.0 }))
    }

    type StartStream =
        tokio_stream::wrappers::ReceiverStream<Result<nestlet_protocol::v1::ProcessEvent, Status>>;

    async fn start(
        &self,
        _: Request<nestlet_protocol::v1::StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        Err(Status::unimplemented("processes"))
    }

    async fn stop(
        &self,
        _: Request<nestlet_protocol::v1::StopRequest>,
    ) -> Result<Response<nestlet_protocol::v1::StopResponse>, Status> {
        Err(Status::unimplemented("processes"))
    }
}

async fn server(stream: std::os::unix::net::UnixStream, version: u32) {
    stream.set_nonblocking(true).unwrap();
    let mut stream = tokio::net::UnixStream::from_std(stream).unwrap();
    let mut transition = [0; TRANSITION.len()];
    stream.read_exact(&mut transition).await.unwrap();
    assert_eq!(transition, TRANSITION);
    let incoming = tokio_stream::once(Ok::<_, io::Error>(stream)).chain(tokio_stream::pending());
    let _ = Server::builder()
        .add_service(ControlServer::new(TestControl(version)))
        .serve_with_incoming(incoming)
        .await;
}

#[tokio::test]
async fn transition_succeeds_and_rejects_mismatched_version() {
    for (version, valid) in [(VERSION, true), (VERSION + 1, false)] {
        let (host, guest) = std::os::unix::net::UnixStream::pair().unwrap();
        let server = tokio::spawn(server(guest, version));
        let result = tokio::time::timeout(Duration::from_secs(2), super::connect(host, VERSION))
            .await
            .expect("transition hung");
        assert_eq!(result.is_ok(), valid);
        if let Err(error) = result {
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
        server.abort();
    }
}

struct DnsControl(u8);

#[tonic::async_trait]
impl nestlet_protocol::v2::control_server::Control for DnsControl {
    type StartStream =
        tokio_stream::wrappers::ReceiverStream<Result<nestlet_protocol::v2::ProcessEvent, Status>>;
    type RunStream = Self::StartStream;

    async fn run(
        &self,
        _: Request<tonic::Streaming<nestlet_protocol::v2::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        panic!("old agent must not receive Run")
    }

    async fn negotiate(
        &self,
        _: Request<nestlet_protocol::v2::NegotiateRequest>,
    ) -> Result<Response<nestlet_protocol::v2::NegotiateResponse>, Status> {
        Ok(Response::new(nestlet_protocol::v2::NegotiateResponse {
            version: 2,
            proxy_env: true,
            initialize_dns: self.0 != 0,
            foreground: self.0 == 4,
            guest_statistics: false,
        }))
    }

    async fn initialize_dns(
        &self,
        request: Request<nestlet_protocol::v2::InitializeDnsRequest>,
    ) -> Result<Response<nestlet_protocol::v2::InitializeDnsResponse>, Status> {
        assert_eq!(request.into_inner().resolver, "192.0.2.53");
        match self.0 {
            1 => Err(Status::failed_precondition("cannot initialize")),
            2 => std::future::pending().await,
            3 | 4 => Ok(Response::new(
                nestlet_protocol::v2::InitializeDnsResponse {},
            )),
            _ => panic!("old agent must not receive initialization"),
        }
    }

    async fn start(
        &self,
        _: Request<nestlet_protocol::v2::StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        panic!("no process should start")
    }

    async fn stop(
        &self,
        _: Request<nestlet_protocol::v2::StopRequest>,
    ) -> Result<Response<nestlet_protocol::v2::StopResponse>, Status> {
        panic!("no process should stop")
    }
}

#[test]
fn dns_initialization_gates_control_and_worker_shutdown() {
    for mode in 0..=4 {
        let (host, guest) = std::os::unix::net::UnixStream::pair().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                guest.set_nonblocking(true).unwrap();
                let mut stream = tokio::net::UnixStream::from_std(guest).unwrap();
                let mut transition = [0; TRANSITION.len()];
                stream.read_exact(&mut transition).await.unwrap();
                let incoming =
                    tokio_stream::once(Ok::<_, io::Error>(stream)).chain(tokio_stream::pending());
                tokio::select! {
                    _ = Server::builder()
                        .add_service(ControlServer::new(TestControl(VERSION)))
                        .add_service(nestlet_protocol::v2::control_server::ControlServer::new(
                            DnsControl(mode),
                        ))
                        .serve_with_incoming(incoming) => {},
                    _ = stopped => {},
                }
            });
        });
        let backend = crate::lifecycle_tests::AlternateBackend::new(
            crate::QemuBackend::new("/bin/true".into(), "/bin/true".into()),
            false,
        );
        let resolver = crate::Backend::capabilities(&backend)
            .user_network
            .unwrap()
            .dns;
        let mut control = super::GuestControl::spawn(host, Some(resolver)).unwrap();
        let result = control.wait_ready(Duration::from_millis(250));
        assert_eq!(result.is_ok(), mode >= 3);
        if mode == 2 {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        }
        assert_eq!(control.connection.is_some(), mode >= 3);
        if let Some((channel, handle)) = &control.connection {
            let (_input, receiver) = tokio::sync::mpsc::channel(1);
            let error = handle
                .block_on(crate::foreground::run(channel.clone(), receiver, mode == 4))
                .expect_err("old guest accepted foreground execution");
            assert_eq!(error.code(), tonic::Code::FailedPrecondition);
            if mode == 4 {
                assert_eq!(
                    error.message(),
                    "guest does not support foreground guest statistics"
                );
            }
        }
        control.stop(Duration::from_secs(2)).unwrap();
        drop(control);
        let _ = stop.send(());
        server.join().unwrap();
    }
}

#[tokio::test]
async fn readiness_only_guest_times_out_and_disconnect_fails() {
    let (host, _guest) = std::os::unix::net::UnixStream::pair().unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), super::connect(host, VERSION))
            .await
            .is_err()
    );
    let (host, guest) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(guest);
    assert!(
        tokio::time::timeout(Duration::from_secs(2), super::connect(host, VERSION))
            .await
            .expect("disconnect hung")
            .is_err()
    );
}
