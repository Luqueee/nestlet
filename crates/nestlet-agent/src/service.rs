use std::sync::Arc;

#[cfg(target_os = "linux")]
use crate::platform::linux::{self, workspace};
use crate::{platform::current, process};

use nestlet_protocol::{
    READY, TRANSITION, VERSION,
    v3::{
        ConfigureLanRequest, FileData, LanObservation, MountFilesystemRequest,
        MountFilesystemResponse, NegotiateRequest, NegotiateResponse, ObserveLanRequest,
        ReadFileRequest, StartRequest, StopRequest, StopResponse, WriteFileInput,
        WriteFileResponse,
        control_server::{Control, ControlServer},
    },
};
use tonic::{Request, Response, Status};

#[derive(Default, Clone)]
struct ControlService {
    processes: Arc<process::Processes>,
    #[cfg(target_os = "linux")]
    lan: Arc<linux::network::Lan>,
}

fn validate_root(request: &StartRequest, workspace_only: bool) -> Result<(), &'static str> {
    use nestlet_protocol::v3::ProcessRoot;
    match ProcessRoot::try_from(request.root) {
        Ok(ProcessRoot::Workspace) => Ok(()),
        Ok(ProcessRoot::Guest) if !workspace_only => {
            if request.user.is_some() || !request.proxy_env.is_empty() {
                Err("guest root does not support user or proxy environment")
            } else {
                Ok(())
            }
        }
        _ => Err("valid process root required"),
    }
}

#[cfg(target_os = "linux")]
/// The root a foreground `Run` may ask for. A guest-root process may name a user (resolved by the
/// agent from the guest's own account files); the workspace proxy defaults are workspace-only.
fn validate_run_root(request: &StartRequest) -> Result<(), &'static str> {
    use nestlet_protocol::v3::ProcessRoot;
    match ProcessRoot::try_from(request.root) {
        Ok(ProcessRoot::Workspace) => Ok(()),
        Ok(ProcessRoot::Guest) if request.proxy_env.is_empty() => Ok(()),
        Ok(ProcessRoot::Guest) => Err("guest root does not support proxy environment"),
        _ => Err("valid process root required"),
    }
}

#[cfg(target_os = "linux")]
/// Whether a guest-root request names what the agent will exec: an argv, an absolute cwd and
/// well-formed environment entries, none with a NUL.
fn valid_guest_process(request: &StartRequest) -> bool {
    let cwd = request.cwd.as_deref().unwrap_or("");
    !request.argv.is_empty()
        && !request.argv[0].is_empty()
        && request.argv.iter().all(|arg| !arg.contains('\0'))
        && cwd.starts_with('/')
        && !cwd.contains('\0')
        && request.env.iter().all(|entry| {
            !entry.key.is_empty() && !entry.key.contains(['=', '\0']) && !entry.value.contains('\0')
        })
}

#[cfg(target_os = "linux")]
fn file_root(root: i32) -> Option<nestlet_protocol::v3::ProcessRoot> {
    use nestlet_protocol::v3::ProcessRoot;
    match ProcessRoot::try_from(root) {
        Ok(root @ (ProcessRoot::Guest | ProcessRoot::Workspace)) => Some(root),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn file_status(error: &std::io::Error) -> Status {
    use std::io::ErrorKind;
    let message = error.to_string();
    match error.kind() {
        ErrorKind::NotFound => Status::not_found(message),
        ErrorKind::PermissionDenied => Status::permission_denied(message),
        ErrorKind::InvalidInput | ErrorKind::NotADirectory | ErrorKind::IsADirectory => {
            Status::invalid_argument(message)
        }
        ErrorKind::FileTooLarge | ErrorKind::StorageFull => Status::resource_exhausted(message),
        _ => Status::internal(message),
    }
}

#[cfg(target_os = "linux")]
fn lan_status(error: std::io::Error) -> Status {
    use std::io::ErrorKind;
    let message = error.to_string();
    match error.kind() {
        ErrorKind::InvalidInput => Status::invalid_argument(message),
        ErrorKind::NotFound => Status::not_found(message),
        _ => Status::failed_precondition(message),
    }
}

#[tonic::async_trait]
impl Control for ControlService {
    type StartStream = process::ProcessStream;
    type RunStream = process::ProcessStream;
    type ReadFileStream = tokio_stream::wrappers::ReceiverStream<Result<FileData, Status>>;

    async fn negotiate(
        &self,
        request: Request<NegotiateRequest>,
    ) -> Result<Response<NegotiateResponse>, Status> {
        if request.into_inner().version != VERSION {
            return Err(Status::failed_precondition("unsupported control version"));
        }
        Ok(Response::new(NegotiateResponse {
            version: VERSION,
            platform: Some(current::platform()),
            capabilities: current::capabilities(),
        }))
    }

    async fn configure_network(
        &self,
        request: Request<nestlet_protocol::v3::ConfigureNetworkRequest>,
    ) -> Result<Response<nestlet_protocol::v3::ConfigureNetworkResponse>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "workspace DNS is not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            let resolver = workspace::dns_resolver(&request.into_inner())
                .map_err(|_| Status::invalid_argument("invalid IPv4 resolver"))?;
            tokio::task::spawn_blocking(move || workspace::initialize_dns(resolver))
                .await
                .map_err(|e| Status::internal(format!("DNS initialization task: {e}")))?
                .map_err(|e| Status::failed_precondition(format!("DNS initialization: {e}")))?;
            Ok(Response::new(
                nestlet_protocol::v3::ConfigureNetworkResponse {},
            ))
        }
    }

    async fn mount_filesystem(
        &self,
        request: Request<MountFilesystemRequest>,
    ) -> Result<Response<MountFilesystemResponse>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "filesystem mounts are not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            let request = request.into_inner();
            let root = file_root(request.root)
                .ok_or_else(|| Status::invalid_argument("a root is required"))?;
            tokio::task::spawn_blocking(move || {
                linux::mount::mount(
                    root,
                    &request.path,
                    &request.tag,
                    request.read_only,
                    request.replace_stale,
                )
            })
            .await
            .map_err(|e| Status::internal(format!("filesystem mount task: {e}")))?
            .map(|()| Response::new(MountFilesystemResponse {}))
            .map_err(|error| file_status(&error))
        }
    }

    async fn configure_lan(
        &self,
        request: Request<ConfigureLanRequest>,
    ) -> Result<Response<LanObservation>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "LAN networking is not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            let lan = self.lan.clone();
            let request = request.into_inner();
            tokio::task::spawn_blocking(move || lan.configure(&request))
                .await
                .map_err(|e| Status::internal(format!("LAN configuration task: {e}")))?
                .map(Response::new)
                .map_err(lan_status)
        }
    }

    async fn observe_lan(
        &self,
        request: Request<ObserveLanRequest>,
    ) -> Result<Response<LanObservation>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "LAN networking is not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            let lan = self.lan.clone();
            let mac = request.into_inner().mac;
            tokio::task::spawn_blocking(move || {
                let mac = match mac.as_str() {
                    "" => None,
                    text => Some(linux::network::parse_mac(text).ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid MAC address")
                    })?),
                };
                lan.observe(mac)
            })
            .await
            .map_err(|e| Status::internal(format!("LAN observation task: {e}")))?
            .map(Response::new)
            .map_err(lan_status)
        }
    }

    async fn start(
        &self,
        request: Request<StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        let request = request.into_inner();
        validate_root(&request, false).map_err(Status::invalid_argument)?;
        let stream = if request.root == nestlet_protocol::v3::ProcessRoot::Guest as i32 {
            self.processes.start(request).await.map_err(|e| *e)?
        } else {
            #[cfg(target_os = "macos")]
            {
                return Err(Status::failed_precondition(
                    "workspace root is not supported by this guest",
                ));
            }
            #[cfg(target_os = "linux")]
            {
                let context = tokio::task::spawn_blocking(move || workspace::prepare(request))
                    .await
                    .map_err(|e| Status::internal(format!("workspace preparation task: {e}")))?
                    .map_err(|e| Status::invalid_argument(format!("workspace context: {e}")))?;
                self.processes
                    .start_workspace(context)
                    .await
                    .map_err(|e| *e)?
            }
        };
        Ok(Response::new(stream))
    }

    async fn run(
        &self,
        request: Request<tonic::Streaming<nestlet_protocol::v3::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "foreground execution is not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            use nestlet_protocol::v3::run_input::Input;
            let mut input = request.into_inner();
            let start = match input.message().await? {
                Some(nestlet_protocol::v3::RunInput {
                    input: Some(Input::Start(start)),
                }) => start,
                _ => return Err(Status::invalid_argument("first input must be start")),
            };
            let mut request = start
                .process
                .ok_or_else(|| Status::invalid_argument("process is required"))?;
            validate_run_root(&request).map_err(Status::invalid_argument)?;
            if request.ignore_output {
                return Err(Status::invalid_argument(
                    "foreground output cannot be ignored",
                ));
            }
            if start
                .terminal
                .as_ref()
                .is_some_and(|size| !linux::process::valid_size(size))
            {
                return Err(Status::invalid_argument("invalid terminal size"));
            }
            if request.root == nestlet_protocol::v3::ProcessRoot::Guest as i32 {
                if !valid_guest_process(&request) {
                    return Err(Status::invalid_argument("invalid process"));
                }
                // The account files are the guest's own; what they say is not reported back.
                let identity = match request.user.clone() {
                    Some(user) => Some(
                        tokio::task::spawn_blocking(move || workspace::guest_identity(&user))
                            .await
                            .map_err(|_| Status::internal("user resolution task failed"))?
                            .map_err(|_| Status::invalid_argument("invalid user"))?,
                    ),
                    None => None,
                };
                request.user = None;
                let stream = self
                    .processes
                    .run_guest(request, identity, start.stdin, start.terminal, input)
                    .await
                    .map_err(|e| *e)?;
                return Ok(Response::new(stream));
            }
            let context = tokio::task::spawn_blocking(move || workspace::prepare(request))
                .await
                .map_err(|_| Status::internal("workspace preparation task failed"))?
                .map_err(|_| Status::invalid_argument("invalid workspace context"))?;
            let stream = self
                .processes
                .run_workspace(
                    context,
                    start.stdin,
                    start.terminal,
                    start.guest_statistics,
                    input,
                )
                .await
                .map_err(|e| *e)?;
            Ok(Response::new(stream))
        }
    }

    async fn read_file(
        &self,
        request: Request<ReadFileRequest>,
    ) -> Result<Response<Self::ReadFileStream>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "files are not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            let request = request.into_inner();
            let root = file_root(request.root)
                .ok_or_else(|| Status::invalid_argument("a valid root is required"))?;
            let (sender, receiver) = tokio::sync::mpsc::channel(4);
            tokio::task::spawn_blocking(move || {
                let result = linux::files::read(root, &request.path, request.max_bytes, |data| {
                    sender.blocking_send(Ok(FileData { data })).is_ok()
                });
                if let Err(error) = result {
                    let _ = sender.blocking_send(Err(file_status(&error)));
                }
            });
            Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
                receiver,
            )))
        }
    }

    async fn write_file(
        &self,
        request: Request<tonic::Streaming<WriteFileInput>>,
    ) -> Result<Response<WriteFileResponse>, Status> {
        #[cfg(target_os = "macos")]
        {
            let _ = request;
            Err(Status::failed_precondition(
                "files are not supported by this guest",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            use nestlet_protocol::v3::write_file_input::Input;
            let mut input = request.into_inner();
            let header = match input.message().await? {
                Some(WriteFileInput {
                    input: Some(Input::Header(header)),
                }) => header,
                _ => return Err(Status::invalid_argument("first input must be the header")),
            };
            let root = file_root(header.root)
                .ok_or_else(|| Status::invalid_argument("a valid root is required"))?;
            let (sender, mut receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
            let writer = tokio::task::spawn_blocking(move || {
                let mut writer = linux::files::Writer::create(
                    root,
                    &header.path,
                    header.mode,
                    header.max_bytes,
                )?;
                while let Some(data) = receiver.blocking_recv() {
                    writer.write(&data)?;
                }
                Ok::<_, std::io::Error>(writer)
            });
            // The writer is committed only when the whole stream arrived; a failure or a dropped
            // caller drops it, which removes the temporary file.
            let mut failure = None;
            loop {
                match input.message().await {
                    Ok(Some(WriteFileInput {
                        input: Some(Input::Data(data)),
                    })) => {
                        if sender.send(data).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Ok(Some(_)) => {
                        failure = Some(Status::invalid_argument("only data may follow the header"));
                        break;
                    }
                    Err(status) => {
                        failure = Some(status);
                        break;
                    }
                }
            }
            drop(sender);
            let writer = writer
                .await
                .map_err(|_| Status::internal("file write task failed"))?
                .map_err(|error| file_status(&error))?;
            if let Some(status) = failure {
                return Err(status);
            }
            let size = tokio::task::spawn_blocking(move || writer.commit())
                .await
                .map_err(|_| Status::internal("file write task failed"))?
                .map_err(|error| file_status(&error))?;
            Ok(Response::new(WriteFileResponse { size_bytes: size }))
        }
    }

    async fn stop(&self, request: Request<StopRequest>) -> Result<Response<StopResponse>, Status> {
        Ok(Response::new(
            self.processes
                .stop(request.into_inner().id)
                .await
                .map_err(|e| *e)?,
        ))
    }
}

/// The control port shared by consecutive control sessions.
///
/// A machine restored from a memory image wakes up in the middle of a session whose other
/// end, in the host, no longer exists. The new host connection first sends garbage that
/// ends that session with a protocol error; the agent then drains the port and announces
/// readiness again, as at boot, keeping its processes.
#[cfg(target_os = "linux")]
mod resumable {
    use std::io;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use std::time::Duration;

    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
    use tokio::sync::oneshot;
    use tokio_stream::StreamExt;
    use tonic::transport::server::Connected;

    use super::{ControlServer, ControlService, READY, TRANSITION};
    use crate::platform::linux::Port;

    /// How long the port must stay silent before a new session may start.
    const QUIET: Duration = Duration::from_millis(300);

    #[derive(Clone)]
    struct Shared(Arc<Mutex<Port>>);

    impl AsyncRead for Shared {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Shared {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_write(cx, buf)
        }
        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_flush(cx)
        }
        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut *self.0.lock().unwrap()).poll_shutdown(cx)
        }
    }

    /// One connection's view of the port. Dropping it ends the session.
    struct Session {
        port: Shared,
        _ended: oneshot::Sender<()>,
    }

    impl Connected for Session {
        type ConnectInfo = ();
        fn connect_info(&self) {}
    }

    impl AsyncRead for Session {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.port).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Session {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.port).poll_write(cx, buf)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.port).poll_flush(cx)
        }
        // A session ending must not close the port's write half: that stops the bridge thread
        // for good and the next session could not talk.
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.port).poll_flush(cx)
        }
    }

    pub(super) async fn run(
        port: Port,
        service: ControlService,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let port = Shared(Arc::new(Mutex::new(port)));
        loop {
            let mut handshake = port.clone();
            handshake.write_all(READY).await?;
            let mut transition = [0; TRANSITION.len()];
            handshake.read_exact(&mut transition).await?;
            if transition != TRANSITION {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid control transition",
                )
                .into());
            }
            let (ended, wait) = oneshot::channel::<()>();
            let session = Session {
                port: port.clone(),
                _ended: ended,
            };
            let incoming =
                tokio_stream::once(Ok::<_, io::Error>(session)).chain(tokio_stream::pending());
            super::server()
                .add_service(ControlServer::new(service.clone()))
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = wait.await;
                })
                .await?;
            // Discard what the host sent to end the session, until the port is quiet.
            let mut sink = [0u8; 4096];
            let mut reader = port.clone();
            while let Ok(Ok(count)) = tokio::time::timeout(QUIET, reader.read(&mut sink)).await {
                if count == 0 {
                    break;
                }
            }
        }
    }
}

/// The server of one control session.
///
/// Input a process has not read yet counts against the window of the one connection that
/// every RPC shares, so that window must never run out. What the guest holds is bounded by
/// each stream's own window, small because a machine may have little memory: 32 processes
/// that do not read hold 8 MiB.
fn server() -> tonic::transport::Server {
    tonic::transport::Server::builder()
        .initial_connection_window_size(u32::MAX >> 1)
        .initial_stream_window_size(256 * 1024)
}

#[cfg(target_os = "linux")]
pub(crate) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    resumable::run(current::open_port().await?, ControlService::default()).await
}

#[cfg(not(target_os = "linux"))]
pub(crate) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::io;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_stream::StreamExt;
    let mut port = current::open_port().await?;
    port.write_all(READY).await?;
    let mut transition = [0; TRANSITION.len()];
    port.read_exact(&mut transition).await?;
    if transition != TRANSITION {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "invalid control transition").into(),
        );
    }
    let incoming = tokio_stream::once(Ok::<_, io::Error>(port)).chain(tokio_stream::pending());
    server()
        .add_service(ControlServer::new(ControlService::default()))
        .serve_with_incoming(incoming)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestlet_protocol::v3::{Env, ProcessRoot};

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn unread_process_input_does_not_stop_other_operations_and_stays_bounded() {
        use nestlet_protocol::v3::{
            RunInput, RunStart, control_client::ControlClient, process_event::Event, run_input,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;
        use tokio_stream::{StreamExt, wrappers::ReceiverStream};

        const UNREAD: usize = 32;
        const WAIT: Duration = Duration::from_secs(5);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (connection, _) = listener.accept().await.unwrap();
            let incoming = tokio_stream::once(Ok::<_, std::io::Error>(connection))
                .chain(tokio_stream::pending());
            server()
                .add_service(ControlServer::new(ControlService::default()))
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });
        let channel = tonic::transport::Endpoint::from_shared(format!("http://{address}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        let mut client = ControlClient::new(channel);
        // Signals are stubbed in unit tests: the processes end when this file is removed.
        struct Running(std::path::PathBuf);
        impl Drop for Running {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let running = Running(
            std::env::temp_dir().join(format!("nestlet-unread-input-{}", std::process::id())),
        );
        std::fs::write(&running.0, "").unwrap();
        let input = |input| RunInput { input: Some(input) };
        let start = || {
            let wait = format!("while [ -e '{}' ]; do sleep 0.1; done", running.0.display());
            input(run_input::Input::Start(RunStart {
                process: Some(StartRequest {
                    root: ProcessRoot::Guest as i32,
                    argv: vec!["/bin/sh".into(), "-c".into(), wait],
                    cwd: Some("/".into()),
                    ..Default::default()
                }),
                stdin: true,
                ..Default::default()
            }))
        };
        // Processes that never read their input, each with a client that keeps writing it.
        let accepted = Arc::new(AtomicUsize::new(0));
        let mut unread = Vec::new();
        for _ in 0..UNREAD - 1 {
            let (writer, receiver) = tokio::sync::mpsc::channel(1);
            writer.send(start()).await.unwrap();
            let mut events = tokio::time::timeout(WAIT, client.run(ReceiverStream::new(receiver)))
                .await
                .expect("a process never started")
                .unwrap()
                .into_inner();
            let started = events.message().await.unwrap().unwrap().event;
            assert!(matches!(started, Some(Event::Started(_))));
            let accepted = accepted.clone();
            tokio::spawn(async move {
                let frame = input(run_input::Input::Stdin(vec![0; 8192]));
                while writer.send(frame.clone()).await.is_ok() {
                    accepted.fetch_add(8192, Ordering::SeqCst);
                }
            });
            unread.push(events);
        }
        // Until every writer is blocked: nothing more was taken for a while.
        let mut written = 0;
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let now = accepted.load(Ordering::SeqCst);
            if now == written {
                break;
            }
            written = now;
        }
        // Backpressure: an unread writer is stopped by its own stream's window.
        assert!(written < UNREAD * 4 * 1024 * 1024, "{written}");
        // Both calls send data of their own to the server.
        let (writer, receiver) = tokio::sync::mpsc::channel(1);
        writer.send(start()).await.unwrap();
        tokio::time::timeout(WAIT, client.run(ReceiverStream::new(receiver)))
            .await
            .expect("a new process never started")
            .unwrap();
        let stopped = tokio::time::timeout(WAIT, client.stop(StopRequest { id: u64::MAX }))
            .await
            .expect("a stop was never answered");
        assert_eq!(stopped.unwrap_err().code(), tonic::Code::NotFound);
    }

    #[test]
    fn roots_are_explicit_and_guest_options_are_rejected() {
        let mut request = StartRequest::default();
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "valid process root required"
        );
        request.root = 99;
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "valid process root required"
        );
        request.root = ProcessRoot::Guest as i32;
        assert!(validate_root(&request, false).is_ok());
        assert_eq!(
            validate_root(&request, true).unwrap_err(),
            "valid process root required"
        );
        request.user = Some(String::new());
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "guest root does not support user or proxy environment"
        );
        request.user = None;
        request.proxy_env.push(Env {
            key: "HTTP_PROXY".into(),
            value: "x".into(),
        });
        assert_eq!(
            validate_root(&request, false).unwrap_err(),
            "guest root does not support user or proxy environment"
        );
        request.root = ProcessRoot::Workspace as i32;
        assert!(validate_root(&request, true).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn foreground_runs_in_either_root_with_a_user_only_in_the_guest_root() {
        let mut request = StartRequest {
            root: ProcessRoot::Guest as i32,
            user: Some("1000:1000".into()),
            argv: vec!["/bin/true".into()],
            cwd: Some("/".into()),
            ..Default::default()
        };
        assert!(validate_run_root(&request).is_ok());
        assert!(valid_guest_process(&request));
        request.proxy_env.push(Env {
            key: "HTTP_PROXY".into(),
            value: "x".into(),
        });
        assert_eq!(
            validate_run_root(&request).unwrap_err(),
            "guest root does not support proxy environment"
        );
        request.root = ProcessRoot::Unspecified as i32;
        assert!(validate_run_root(&request).is_err());
        request.root = ProcessRoot::Workspace as i32;
        assert!(validate_run_root(&request).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_guest_process_needs_an_argv_an_absolute_cwd_and_clean_strings() {
        let ok = StartRequest {
            root: ProcessRoot::Guest as i32,
            argv: vec!["/bin/true".into(), "x".into()],
            cwd: Some("/tmp".into()),
            env: vec![Env {
                key: "A".into(),
                value: "b".into(),
            }],
            ..Default::default()
        };
        assert!(valid_guest_process(&ok));
        let bad = |change: &dyn Fn(&mut StartRequest)| {
            let mut request = ok.clone();
            change(&mut request);
            assert!(!valid_guest_process(&request));
        };
        bad(&|r| r.argv.clear());
        bad(&|r| r.argv[0].clear());
        bad(&|r| r.argv[1] = "a\0b".into());
        bad(&|r| r.cwd = None);
        bad(&|r| r.cwd = Some("relative".into()));
        bad(&|r| r.cwd = Some("/a\0".into()));
        bad(&|r| r.env[0].key = String::new());
        bad(&|r| r.env[0].key = "A=B".into());
        bad(&|r| r.env[0].value = "\0".into());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_guest_announces_guest_foreground_with_foreground() {
        let capabilities = current::capabilities();
        use nestlet_protocol::v3::Capability;
        assert!(capabilities.contains(&(Capability::Foreground as i32)));
        assert!(capabilities.contains(&(Capability::GuestForeground as i32)));
    }

    #[tokio::test]
    async fn negotiation_rejects_wrong_version() {
        let service = ControlService::default();
        assert_eq!(
            service
                .negotiate(Request::new(NegotiateRequest {
                    version: VERSION - 1
                }))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::FailedPrecondition,
        );
        let response = service
            .negotiate(Request::new(NegotiateRequest { version: VERSION }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(response.version, VERSION);
        assert!(response.platform.is_some());
        #[cfg(target_os = "macos")]
        {
            let platform = response.platform.unwrap();
            assert_eq!(platform.os, nestlet_protocol::v3::Os::Macos as i32);
            assert_eq!(platform.arch, nestlet_protocol::v3::Arch::Arm64 as i32);
            // Guest-root execution needs no capability; nothing else is implemented.
            assert!(response.capabilities.is_empty());
        }
    }
}
