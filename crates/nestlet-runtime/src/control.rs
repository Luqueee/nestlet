use std::io;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hyper_util::rt::TokioIo;
use nestlet_protocol::{
    NEGOTIATE_PATH, TRANSITION,
    v1::{NegotiateRequest, NegotiateResponse},
};
use tokio::io::AsyncWriteExt;
use tonic::transport::{Channel, Endpoint};

/// Owns the runtime and transport on a dedicated thread, independent of callers.
#[derive(Debug)]
pub(crate) struct GuestControl {
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    ready: mpsc::Receiver<io::Result<(Channel, tokio::runtime::Handle)>>,
    done: mpsc::Receiver<()>,
    finished: bool,
    pub(crate) connection: Option<(Channel, tokio::runtime::Handle)>,
    pub(crate) processes: Arc<std::sync::atomic::AtomicUsize>,
}

impl GuestControl {
    pub(crate) fn spawn(
        stream: UnixStream,
        initialize_dns: Option<std::net::Ipv4Addr>,
    ) -> io::Result<Self> {
        let (cancel, mut cancelled) = tokio::sync::oneshot::channel();
        let (ready_tx, ready) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("nestlet-control".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => runtime.block_on(async move {
                        let result = tokio::select! {
                            result = async {
                                let channel = connect(stream, nestlet_protocol::VERSION).await?;
                                if let Some(resolver) = initialize_dns {
                                    initialize_workspace_dns(channel.clone(), resolver).await?;
                                }
                                Ok(channel)
                            } => result,
                            _ = &mut cancelled => return,
                        };
                        match result {
                            Ok(channel) => {
                                if ready_tx
                                    .send(Ok((channel, tokio::runtime::Handle::current())))
                                    .is_ok()
                                {
                                    let _ = cancelled.await;
                                }
                            }
                            Err(error) => {
                                let _ = ready_tx.send(Err(error));
                            }
                        }
                    }),
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
                let _ = done_tx.send(());
            })?;
        Ok(Self {
            cancel: Some(cancel),
            ready,
            done,
            finished: false,
            connection: None,
            processes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    pub(crate) fn wait_ready(&mut self, timeout: Duration) -> io::Result<()> {
        let result = match self.ready.recv_timeout(timeout) {
            Ok(Ok(connection)) => {
                self.connection = Some(connection);
                Ok(())
            }
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "guest control transition timed out",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::other(
                "guest control worker exited during transition",
            )),
        };
        if result.is_err() {
            self.cancel.take();
        }
        result
    }

    pub(crate) fn stop(&mut self, timeout: Duration) -> io::Result<()> {
        self.cancel.take();
        match self.done.recv_timeout(timeout) {
            Ok(()) => {
                self.finished = true;
                Ok(())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "guest control worker shutdown timed out",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.finished = true;
                Err(io::Error::other(
                    "guest control worker failed during shutdown",
                ))
            }
        }
    }
}

async fn initialize_workspace_dns(
    channel: Channel,
    resolver: std::net::Ipv4Addr,
) -> io::Result<()> {
    let mut client = tonic::client::Grpc::new(channel);
    client.ready().await.map_err(io::Error::other)?;
    let response: tonic::Response<nestlet_protocol::v2::NegotiateResponse> = client
        .unary(
            tonic::Request::new(nestlet_protocol::v2::NegotiateRequest { version: 2 }),
            tonic::codegen::http::uri::PathAndQuery::from_static(
                "/nestlet.control.v2.Control/Negotiate",
            ),
            tonic::codec::ProstCodec::default(),
        )
        .await
        .map_err(io::Error::other)?;
    let response = response.into_inner();
    if response.version != 2 || !response.initialize_dns {
        return Err(io::Error::other(
            "guest does not support workspace DNS initialization",
        ));
    }
    client.ready().await.map_err(io::Error::other)?;
    let _: tonic::Response<nestlet_protocol::v2::InitializeDnsResponse> = client
        .unary(
            tonic::Request::new(nestlet_protocol::v2::InitializeDnsRequest {
                resolver: resolver.to_string(),
            }),
            tonic::codegen::http::uri::PathAndQuery::from_static(
                "/nestlet.control.v2.Control/InitializeDns",
            ),
            tonic::codec::ProstCodec::default(),
        )
        .await
        .map_err(io::Error::other)?;
    Ok(())
}

pub(crate) async fn connect(stream: UnixStream, version: u32) -> io::Result<Channel> {
    stream.set_nonblocking(true)?;
    let mut stream = tokio::net::UnixStream::from_std(stream)?;
    stream.write_all(TRANSITION).await?;
    let stream = Arc::new(Mutex::new(Some(stream)));
    let endpoint = Endpoint::from_static("http://[::]:50051");
    let channel = endpoint
        .connect_with_connector(tower::service_fn(move |_| {
            let stream = stream.lock().expect("connector mutex poisoned").take();
            async move {
                stream
                    .map(TokioIo::new)
                    .ok_or_else(|| io::Error::other("guest control reconnection unsupported"))
            }
        }))
        .await
        .map_err(io::Error::other)?;
    let mut client = tonic::client::Grpc::new(channel.clone());
    client.ready().await.map_err(io::Error::other)?;
    let response: tonic::Response<NegotiateResponse> = client
        .unary(
            tonic::Request::new(NegotiateRequest { version }),
            tonic::codegen::http::uri::PathAndQuery::from_static(NEGOTIATE_PATH),
            tonic::codec::ProstCodec::default(),
        )
        .await
        .map_err(io::Error::other)?;
    let response = response.into_inner();
    if response.version != version {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "guest control version mismatch",
        ));
    }
    Ok(channel)
}

#[cfg(test)]
#[path = "../tests/unit/control.rs"]
mod tests;
