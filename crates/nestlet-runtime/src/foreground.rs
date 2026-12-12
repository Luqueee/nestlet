use std::time::Duration;

use nestlet_protocol::v2::{NegotiateRequest, NegotiateResponse, ProcessEvent, RunInput};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::client::Grpc;
use tonic::codec::ProstCodec;
use tonic::codegen::http::uri::PathAndQuery;
use tonic::transport::Channel;
use tonic::{Request, Status, Streaming};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) async fn run(
    channel: Channel,
    input: mpsc::Receiver<RunInput>,
    guest_statistics: bool,
) -> Result<Streaming<ProcessEvent>, Box<Status>> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, connect(channel, input, guest_statistics))
        .await
        .map_err(|_| Status::deadline_exceeded("guest foreground handshake timed out"))?
}

async fn connect(
    channel: Channel,
    input: mpsc::Receiver<RunInput>,
    guest_statistics: bool,
) -> Result<Streaming<ProcessEvent>, Box<Status>> {
    let mut client = Grpc::new(channel);
    client.ready().await.map_err(unavailable)?;
    let response: tonic::Response<NegotiateResponse> = client
        .unary(
            Request::new(NegotiateRequest { version: 2 }),
            PathAndQuery::from_static("/nestlet.control.v2.Control/Negotiate"),
            ProstCodec::default(),
        )
        .await
        .map_err(unavailable)?;
    let capabilities = response.into_inner();
    if capabilities.version != 2 || !capabilities.foreground {
        return Err(
            Status::failed_precondition("guest does not support foreground execution").into(),
        );
    }
    if guest_statistics && !capabilities.guest_statistics {
        return Err(Status::failed_precondition(
            "guest does not support foreground guest statistics",
        )
        .into());
    }
    client.ready().await.map_err(unavailable)?;
    client
        .streaming(
            Request::new(ReceiverStream::new(input)),
            PathAndQuery::from_static("/nestlet.control.v2.Control/Run"),
            ProstCodec::default(),
        )
        .await
        .map(tonic::Response::into_inner)
        .map_err(|status| Status::new(status.code(), "guest rejected foreground execution").into())
}

fn unavailable(_: impl std::fmt::Display) -> Status {
    Status::unavailable("guest foreground control unavailable")
}
