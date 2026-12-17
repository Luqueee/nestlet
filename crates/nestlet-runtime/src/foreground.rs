use std::time::Duration;

use crate::control::GuestSession;
use nestlet_protocol::v3::{Capability, ProcessEvent, RunInput, control_client::ControlClient};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Status, Streaming};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) async fn run(
    session: &GuestSession,
    input: mpsc::Receiver<RunInput>,
    guest_statistics: bool,
    workspace_proxy: bool,
) -> Result<Streaming<ProcessEvent>, Box<Status>> {
    if !session.supports(Capability::WorkspaceRoot) || !session.supports(Capability::Foreground) {
        return Err(
            Status::failed_precondition("guest does not support foreground execution").into(),
        );
    }
    if guest_statistics && !session.supports(Capability::GuestStatistics) {
        return Err(Status::failed_precondition(
            "guest does not support foreground guest statistics",
        )
        .into());
    }
    if workspace_proxy && !session.supports(Capability::WorkspaceProxyEnv) {
        return Err(
            Status::failed_precondition("guest does not support workspace proxy defaults").into(),
        );
    }
    open(session, input).await
}

/// A foreground process in the guest's own root, which a guest without `GuestForeground` lacks.
pub(crate) async fn run_guest(
    session: &GuestSession,
    input: mpsc::Receiver<RunInput>,
) -> Result<Streaming<ProcessEvent>, Box<Status>> {
    if !session.supports(Capability::Foreground) || !session.supports(Capability::GuestForeground) {
        return Err(Status::failed_precondition(
            "guest does not support guest-root foreground execution",
        )
        .into());
    }
    open(session, input).await
}

async fn open(
    session: &GuestSession,
    input: mpsc::Receiver<RunInput>,
) -> Result<Streaming<ProcessEvent>, Box<Status>> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        ControlClient::new(session.channel.clone())
            .run(ReceiverStream::new(input))
            .await
            .map(tonic::Response::into_inner)
            .map_err(|status| {
                Status::new(status.code(), "guest rejected foreground execution").into()
            })
    })
    .await
    .map_err(|_| Status::deadline_exceeded("guest foreground handshake timed out"))?
}
