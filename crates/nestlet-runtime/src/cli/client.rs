use prost::Message;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request, Status, Streaming, client::Grpc, codec::ProstCodec, codegen::http::uri::PathAndQuery,
    transport::Channel,
};

use crate::host_grpc::wire;

pub(super) struct Client(Grpc<Channel>);

impl Client {
    pub(super) fn new(channel: Channel) -> Self {
        Self(Grpc::new(channel))
    }

    async fn unary<I, O>(&mut self, path: &'static str, request: I) -> Result<O, Box<Status>>
    where
        I: Message + Send + 'static,
        O: Message + Default + Send + 'static,
    {
        self.0
            .ready()
            .await
            .map_err(|_| Status::unavailable("host connection unavailable"))?;
        self.0
            .unary(
                Request::new(request),
                PathAndQuery::from_static(path),
                ProstCodec::default(),
            )
            .await
            .map(tonic::Response::into_inner)
            .map_err(Into::into)
    }

    pub(super) async fn list(&mut self) -> Result<wire::ListResponse, Box<Status>> {
        self.unary("/nestlet.host.v1.Workspaces/List", wire::ListRequest {})
            .await
    }

    pub(super) async fn inspect(
        &mut self,
        reference: wire::WorkspaceRef,
    ) -> Result<wire::WorkspaceStatus, Box<Status>> {
        self.unary("/nestlet.host.v1.Workspaces/Inspect", reference)
            .await
    }

    pub(super) async fn release(
        &mut self,
        reference: wire::WorkspaceRef,
    ) -> Result<wire::WorkspaceStatus, Box<Status>> {
        self.unary("/nestlet.host.v1.Workspaces/Release", reference)
            .await
    }

    pub(super) async fn attach(
        &mut self,
        input: ReceiverStream<wire::AttachInput>,
    ) -> Result<Streaming<wire::AttachEvent>, Box<Status>> {
        self.0
            .ready()
            .await
            .map_err(|_| Status::unavailable("host connection unavailable"))?;
        self.0
            .streaming(
                Request::new(input),
                PathAndQuery::from_static("/nestlet.host.v1.Workspaces/Attach"),
                ProstCodec::default(),
            )
            .await
            .map(tonic::Response::into_inner)
            .map_err(Into::into)
    }
}
