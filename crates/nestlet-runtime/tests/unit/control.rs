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
