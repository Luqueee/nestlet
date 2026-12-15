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

    pub(super) async fn list(&mut self) -> Result<wire::ListWorkspacesResponse, Box<Status>> {
        self.unary(
            "/nestlet.host.v1.WorkspacesService/ListWorkspaces",
            wire::ListWorkspacesRequest {},
        )
        .await
    }

    pub(super) async fn inspect(
        &mut self,
        reference: wire::GetWorkspaceRequest,
    ) -> Result<wire::Workspace, Box<Status>> {
        self.unary("/nestlet.host.v1.WorkspacesService/GetWorkspace", reference)
            .await
    }

    pub(super) async fn release(
        &mut self,
        reference: wire::ReleaseWorkspaceRequest,
    ) -> Result<wire::Workspace, Box<Status>> {
        self.unary(
            "/nestlet.host.v1.WorkspacesService/ReleaseWorkspace",
            reference,
        )
        .await
    }

    pub(super) async fn attach(
        &mut self,
        input: ReceiverStream<wire::AttachWorkspaceRequest>,
    ) -> Result<Streaming<wire::AttachWorkspaceResponse>, Box<Status>> {
        self.0
            .ready()
            .await
            .map_err(|_| Status::unavailable("host connection unavailable"))?;
        self.0
            .streaming(
                Request::new(input),
                PathAndQuery::from_static("/nestlet.host.v1.WorkspacesService/AttachWorkspace"),
                ProstCodec::default(),
            )
            .await
            .map(tonic::Response::into_inner)
            .map_err(Into::into)
    }
}
