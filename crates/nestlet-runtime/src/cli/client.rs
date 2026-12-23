use prost::Message;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request, Status, Streaming, client::Grpc, codec::ProstCodec, codegen::http::uri::PathAndQuery,
    transport::Channel,
};

use crate::host_grpc::machines::wire;

pub(super) struct Client(Grpc<Channel>);

impl Client {
    pub(super) fn new(channel: Channel) -> Self {
        Self(Grpc::new(channel))
    }

    async fn ready(&mut self) -> Result<(), Box<Status>> {
        self.0
            .ready()
            .await
            .map_err(|_| Status::unavailable("host connection unavailable").into())
    }

    async fn unary<I, O>(&mut self, path: &'static str, request: I) -> Result<O, Box<Status>>
    where
        I: Message + Send + 'static,
        O: Message + Default + Send + 'static,
    {
        self.ready().await?;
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

    pub(super) async fn list(&mut self) -> Result<wire::ListMachinesResponse, Box<Status>> {
        let mut all = wire::ListMachinesResponse::default();
        let mut seen = std::collections::HashSet::new();
        let mut page_token = String::new();
        loop {
            let page: wire::ListMachinesResponse = self
                .unary(
                    "/nestlet.machines.v1.MachinesService/ListMachines",
                    wire::ListMachinesRequest {
                        page_size: 0,
                        page_token: std::mem::take(&mut page_token),
                    },
                )
                .await?;
            all.machines.extend(page.machines);
            if page.next_page_token.is_empty() {
                return Ok(all);
            }
            if !seen.insert(page.next_page_token.clone()) {
                return Err(Box::new(Status::internal("host repeated a page token")));
            }
            page_token = page.next_page_token;
        }
    }

    pub(super) async fn metrics(
        &mut self,
        name: String,
    ) -> Result<wire::GetMachineMetricsResponse, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/GetMachineMetrics",
            wire::GetMachineMetricsRequest { name },
        )
        .await
    }

    pub(super) async fn create_volume(
        &mut self,
        request: wire::CreateVolumeRequest,
    ) -> Result<wire::Volume, Box<Status>> {
        self.unary("/nestlet.machines.v1.MachinesService/CreateVolume", request)
            .await
    }

    pub(super) async fn get_volume(&mut self, name: String) -> Result<wire::Volume, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/GetVolume",
            wire::GetVolumeRequest {
                name,
                id: String::new(),
            },
        )
        .await
    }

    pub(super) async fn delete_volume(
        &mut self,
        name: String,
    ) -> Result<wire::Volume, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/DeleteVolume",
            wire::DeleteVolumeRequest {
                name,
                id: String::new(),
            },
        )
        .await
    }

    pub(super) async fn snapshot(
        &mut self,
        request: wire::CreateSnapshotRequest,
    ) -> Result<wire::Snapshot, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/CreateSnapshot",
            request,
        )
        .await
    }

    pub(super) async fn negotiate(
        &mut self,
    ) -> Result<wire::NegotiateCapabilitiesResponse, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/NegotiateCapabilities",
            wire::NegotiateCapabilitiesRequest {},
        )
        .await
    }

    pub(super) async fn list_snapshots(&mut self) -> Result<Vec<wire::Snapshot>, Box<Status>> {
        let mut all = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut page_token = String::new();
        loop {
            let page: wire::ListSnapshotsResponse = self
                .unary(
                    "/nestlet.machines.v1.MachinesService/ListSnapshots",
                    wire::ListSnapshotsRequest {
                        page_size: 0,
                        page_token,
                    },
                )
                .await?;
            all.extend(page.snapshots);
            if page.next_page_token.is_empty() {
                return Ok(all);
            }
            if !seen.insert(page.next_page_token.clone()) {
                return Err(Box::new(Status::internal("host repeated a page token")));
            }
            page_token = page.next_page_token;
        }
    }

    pub(super) async fn delete_snapshot(
        &mut self,
        name: String,
    ) -> Result<wire::Snapshot, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/DeleteSnapshot",
            wire::DeleteSnapshotRequest {
                name,
                ..Default::default()
            },
        )
        .await
    }

    pub(super) async fn fork(
        &mut self,
        request: wire::ForkMachineRequest,
    ) -> Result<wire::Machine, Box<Status>> {
        self.unary("/nestlet.machines.v1.MachinesService/ForkMachine", request)
            .await
    }

    pub(super) async fn create(
        &mut self,
        request: wire::CreateMachineRequest,
    ) -> Result<wire::Machine, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/CreateMachine",
            request,
        )
        .await
    }

    pub(super) async fn delete(
        &mut self,
        machine_id: String,
    ) -> Result<wire::Machine, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/DeleteMachine",
            wire::DeleteMachineRequest { machine_id },
        )
        .await
    }

    pub(super) async fn stop(&mut self, machine_id: String) -> Result<wire::Machine, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/StopMachine",
            wire::StopMachineRequest { machine_id },
        )
        .await
    }

    pub(super) async fn restart(
        &mut self,
        request: wire::RestartMachineRequest,
    ) -> Result<wire::Machine, Box<Status>> {
        self.unary(
            "/nestlet.machines.v1.MachinesService/RestartMachine",
            request,
        )
        .await
    }

    /// The stream that keeps a machine alive: the host reclaims it when this ends.
    pub(super) async fn own(
        &mut self,
        machine_id: String,
    ) -> Result<Streaming<wire::Machine>, Box<Status>> {
        self.ready().await?;
        self.0
            .server_streaming(
                Request::new(wire::OwnMachineRequest { machine_id }),
                PathAndQuery::from_static("/nestlet.machines.v1.MachinesService/OwnMachine"),
                ProstCodec::default(),
            )
            .await
            .map(tonic::Response::into_inner)
            .map_err(Into::into)
    }

    pub(super) async fn run_process(
        &mut self,
        input: ReceiverStream<wire::RunMachineProcessRequest>,
    ) -> Result<Streaming<wire::RunMachineProcessResponse>, Box<Status>> {
        self.ready().await?;
        self.0
            .streaming(
                Request::new(input),
                PathAndQuery::from_static("/nestlet.machines.v1.MachinesService/RunMachineProcess"),
                ProstCodec::default(),
            )
            .await
            .map(tonic::Response::into_inner)
            .map_err(Into::into)
    }
}
