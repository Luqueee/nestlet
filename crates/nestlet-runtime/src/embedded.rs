// The dispatcher shares tonic's status contract with the host and stream APIs.
#![allow(clippy::result_large_err)]

use std::{
    io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use prost::Message;
use tokio_stream::{Stream, StreamExt};
use tonic::Status;

use crate::host_grpc::machines::{Caller, Service, wire};

/// Encoded protobuf messages, with transport-independent errors and backpressure.
pub type MessageStream = Pin<Box<dyn Stream<Item = Result<Vec<u8>, Status>> + Send + 'static>>;

/// Publishes an import atomically with respect to cancellation.
pub type ImportCommit<'a> =
    dyn FnMut(&mut dyn FnMut() -> Result<Vec<u8>, Status>) -> Result<Vec<u8>, Status> + 'a;

enum CloseState {
    Open,
    Running(tokio::task::JoinHandle<Result<(), String>>),
    Closed(Result<(), String>),
}

/// Bytes that images and the disks prepared from them may take before pulled ones are evicted.
const IMAGE_CACHE_LIMIT: u64 = 20 << 30;

/// Choices of the application that opens an [`EmbeddedRuntime`].
#[derive(Clone, Debug, Default)]
pub struct EmbeddedOptions {
    /// Where images are kept for later runs, by default `nestlet/sdk` in the user's state
    /// directory. Runtimes may share it.
    pub data_dir: Option<PathBuf>,
    /// Bytes that images may take before pulled ones are evicted, by default 20 GiB.
    pub image_cache_limit: Option<u64>,
    /// Existing host bridges this embedded runtime may attach TAPs to. Empty disables bridges.
    pub bridges: Vec<String>,
}

/// One isolated in-process machine service and the processes it owns.
pub struct EmbeddedRuntime {
    service: Service,
    backend: Arc<crate::QemuBackend>,
    storage: Arc<crate::RuntimeStorage>,
    owner: Arc<nestlet_vmm::ProcessOwner>,
    closing: Arc<AtomicBool>,
    close: tokio::sync::Mutex<CloseState>,
    expiry: tokio::task::JoinHandle<()>,
}

fn decode<T: Message + Default>(bytes: &[u8]) -> Result<T, Status> {
    T::decode(bytes).map_err(|error| Status::invalid_argument(format!("invalid protobuf: {error}")))
}

fn caller() -> Caller {
    Caller(rustix::process::geteuid().as_raw())
}

fn encode<T: Message>(message: T) -> Vec<u8> {
    message.encode_to_vec()
}

fn output<S, T>(stream: S) -> MessageStream
where
    S: Stream<Item = Result<T, Status>> + Send + 'static,
    T: Message + 'static,
{
    Box::pin(stream.map(|item| item.map(encode)))
}

impl EmbeddedRuntime {
    /// Verify the engine and open the data directory without starting a VM or daemon.
    pub fn new(
        engine_dir: &Path,
        version: &str,
        manifest_sha256: [u8; 32],
        engine_limit: u64,
        options: &EmbeddedOptions,
    ) -> io::Result<Self> {
        let engine =
            crate::VerifiedEngine::open(engine_dir, version, manifest_sha256, engine_limit)?;
        Self::from_engine(engine, options)
    }

    /// Create a runtime from already verified and sealed engine assets.
    pub fn from_engine(
        engine: crate::VerifiedEngine,
        options: &EmbeddedOptions,
    ) -> io::Result<Self> {
        if !cfg!(target_arch = "x86_64") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "embedded runtime requires Linux x86-64",
            ));
        }
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| io::Error::other("embedded runtime requires a Tokio runtime"))?;
        let kvm = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kvm")
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("embedded runtime needs accessible /dev/kvm: {e}"),
                )
            })?;
        use std::os::fd::AsRawFd;
        if unsafe { libc::ioctl(kvm.as_raw_fd(), 0xae00) } != 12 {
            return Err(io::Error::other(
                "embedded runtime needs KVM API version 12",
            ));
        }
        let data_dir = match &options.data_dir {
            Some(dir) => dir.clone(),
            None => crate::install::state_dir()?.join("sdk"),
        };
        let storage = Arc::new(crate::RuntimeStorage::open(&data_dir)?);
        let owner = storage.process_owner()?;
        let (service, backend) = crate::host_grpc::embedded_service(
            &storage,
            &engine,
            &owner,
            64,
            Duration::from_secs(30),
            options.image_cache_limit.unwrap_or(IMAGE_CACHE_LIMIT),
            options.bridges.clone(),
        )?;
        let closing = Arc::new(AtomicBool::new(false));
        let expiry_service = service.clone();
        let expiry_closing = closing.clone();
        let expiry = handle.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(250));
            while !expiry_closing.load(Ordering::Acquire) {
                tick.tick().await;
                let service = expiry_service.clone();
                if tokio::task::spawn_blocking(move || service.expire())
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            service,
            backend,
            storage,
            owner,
            closing,
            close: tokio::sync::Mutex::new(CloseState::Open),
            expiry,
        })
    }

    fn available(&self) -> Result<(), Status> {
        if self.closing.load(Ordering::Acquire) {
            Err(Status::failed_precondition("embedded runtime is closing"))
        } else {
            Ok(())
        }
    }

    /// Import a borrowed-source copy into this runtime's own disk store.
    pub fn import_disk(
        &self,
        source: std::fs::File,
        id: &str,
        role: &str,
        cancelled: &dyn Fn() -> bool,
        commit: &mut ImportCommit<'_>,
    ) -> Result<Vec<u8>, Status> {
        self.available()?;
        self.service
            .import_disk(source, id, role, &*self.backend, cancelled, commit)
    }

    /// Dispatch one unary request, using the canonical machine-service protobuf messages.
    pub async fn unary(&self, method: &str, request: &[u8]) -> Result<Vec<u8>, Status> {
        self.available()?;
        macro_rules! plain {
            ($method:ident, $ty:ident) => {
                self.service
                    .$method(decode::<wire::$ty>(request)?)
                    .await?
                    .into_inner()
                    .encode_to_vec()
            };
        }
        macro_rules! owned {
            ($method:ident, $ty:ident) => {
                self.service
                    .$method(caller(), decode::<wire::$ty>(request)?)
                    .await?
                    .into_inner()
                    .encode_to_vec()
            };
        }
        Ok(match method {
            "NegotiateCapabilities" => {
                plain!(op_negotiate_capabilities, NegotiateCapabilitiesRequest)
            }
            "ListImages" => plain!(op_list_images, ListImagesRequest),
            "InspectImage" => plain!(op_inspect_image, InspectImageRequest),
            "PullImage" => plain!(op_pull_image, PullImageRequest),
            "TagImage" => owned!(op_tag_image, TagImageRequest),
            "RemoveImage" => owned!(op_remove_image, RemoveImageRequest),
            "PruneImages" => owned!(op_prune_images, PruneImagesRequest),
            "CreateVolume" => owned!(op_create_volume, CreateVolumeRequest),
            "GetVolume" => owned!(op_get_volume, GetVolumeRequest),
            "DeleteVolume" => owned!(op_delete_volume, DeleteVolumeRequest),
            "GetDisk" => owned!(op_get_disk, GetDiskRequest),
            "CreateMachine" => owned!(op_create_machine, CreateMachineRequest),
            "ForkMachine" => owned!(op_fork_machine, ForkMachineRequest),
            "GetMachine" => owned!(op_get_machine, GetMachineRequest),
            "GetMachineMetrics" => owned!(op_get_machine_metrics, GetMachineMetricsRequest),
            "ExecMachineCommand" => owned!(op_exec_machine_command, ExecMachineCommandRequest),
            "PublishMachineImage" => owned!(op_publish_machine_image, PublishMachineImageRequest),
            "StopMachine" => owned!(op_stop_machine, StopMachineRequest),
            "SealMachine" => owned!(op_seal_machine, SealMachineRequest),
            "RestartMachine" => owned!(op_restart_machine, RestartMachineRequest),
            "StartMachineWorkload" => {
                owned!(op_start_machine_workload, StartMachineWorkloadRequest)
            }
            "RenewMachineLease" => owned!(op_renew_machine_lease, RenewMachineLeaseRequest),
            "ListMachines" => owned!(op_list_machines, ListMachinesRequest),
            "DeleteMachine" => owned!(op_delete_machine, DeleteMachineRequest),
            "CreateSnapshot" => owned!(op_create_snapshot, CreateSnapshotRequest),
            "GetSnapshot" => owned!(op_get_snapshot, GetSnapshotRequest),
            "ListSnapshots" => owned!(op_list_snapshots, ListSnapshotsRequest),
            "DeleteSnapshot" => owned!(op_delete_snapshot, DeleteSnapshotRequest),
            "RestoreSnapshot" => owned!(op_restore_snapshot, RestoreSnapshotRequest),
            _ => return Err(Status::unimplemented("unknown unary method")),
        })
    }

    /// Dispatch a client-streaming request; dropping the future cancels the operation.
    pub async fn client_stream(
        &self,
        method: &str,
        input: MessageStream,
    ) -> Result<Vec<u8>, Status> {
        self.available()?;
        macro_rules! call {
            ($method:ident, $ty:ident) => {{
                let messages = input.map(|item| item.and_then(|bytes| decode::<wire::$ty>(&bytes)));
                self.service
                    .$method(caller(), messages)
                    .await?
                    .into_inner()
                    .encode_to_vec()
            }};
        }
        Ok(match method {
            "LoadImage" => call!(load_image_stream, LoadImageRequest),
            "BuildImage" => call!(build_image_stream, BuildImageRequest),
            "UploadMachineFile" => call!(upload_machine_file_stream, UploadMachineFileRequest),
            _ => return Err(Status::unimplemented("unknown client-streaming method")),
        })
    }

    /// Dispatch a server-streaming request. Dropping the stream releases its producer.
    pub async fn server_stream(
        &self,
        method: &str,
        request: &[u8],
    ) -> Result<MessageStream, Status> {
        self.available()?;
        Ok(match method {
            "SaveImage" => output(
                self.service
                    .op_save_image(decode::<wire::SaveImageRequest>(request)?)
                    .await?
                    .into_inner(),
            ),
            "DownloadMachineFile" => output(
                self.service
                    .op_download_machine_file(
                        caller(),
                        decode::<wire::DownloadMachineFileRequest>(request)?,
                    )
                    .await?
                    .into_inner(),
            ),
            "OwnMachine" => output(
                self.service
                    .op_own_machine(caller(), decode::<wire::OwnMachineRequest>(request)?)
                    .await?
                    .into_inner(),
            ),
            _ => return Err(Status::unimplemented("unknown server-streaming method")),
        })
    }

    /// Run a bidirectional process stream with bounded queues and cancellation on drop.
    pub async fn process_stream(&self, input: MessageStream) -> Result<MessageStream, Status> {
        self.available()?;
        let messages = input
            .map(|item| item.and_then(|bytes| decode::<wire::RunMachineProcessRequest>(&bytes)));
        Ok(output(
            self.service
                .run_machine_process_stream(caller(), messages)
                .await?,
        ))
    }

    /// Stop the service and reap its children; concurrent and cancelled closes share one result.
    pub async fn close(&self) -> io::Result<()> {
        let mut state = self.close.lock().await;
        if matches!(*state, CloseState::Open) {
            self.closing.store(true, Ordering::Release);
            self.expiry.abort();
            let service = self.service.clone();
            let owner = self.owner.clone();
            let storage = self.storage.clone();
            *state = CloseState::Running(tokio::spawn(async move {
                let abort = Arc::new(AtomicBool::new(false));
                let flag = abort.clone();
                let mut shutdown = tokio::task::spawn_blocking(move || service.shutdown(&flag));
                let result = match tokio::time::timeout(Duration::from_secs(30), &mut shutdown)
                    .await
                {
                    Ok(result) => result.map_err(|e| format!("shutdown task failed: {e}"))?,
                    Err(_) => {
                        abort.store(true, Ordering::Release);
                        let _ = owner.kill();
                        let _ = tokio::time::timeout(Duration::from_secs(5), &mut shutdown).await;
                        Err("embedded runtime shutdown timed out; cleanup is unconfirmed".into())
                    }
                };
                let killed = owner
                    .kill()
                    .map_err(|e| format!("kill owned processes: {e}"));
                let waited =
                    tokio::task::spawn_blocking(move || owner.wait_all(Duration::from_secs(10)))
                        .await
                        .map_err(|e| format!("reaper task failed: {e}"))?
                        .map_err(|e| format!("reap owned processes: {e}"));
                result.and(killed).and(waited)?;
                // Every process is gone. The application may exit without dropping the runtime.
                tokio::task::spawn_blocking(move || storage.end_session())
                    .await
                    .map_err(|e| format!("cleanup task failed: {e}"))?
                    .map_err(|e| format!("remove runtime files: {e}"))
            }));
        }
        if let CloseState::Running(task) = &mut *state {
            let result = task
                .await
                .unwrap_or_else(|e| Err(format!("close task failed: {e}")));
            *state = CloseState::Closed(result);
        }
        match &*state {
            CloseState::Closed(result) => result.clone().map_err(io::Error::other),
            _ => unreachable!(),
        }
    }
}

impl Drop for EmbeddedRuntime {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        self.expiry.abort();
        let _ = self.owner.kill();
    }
}
