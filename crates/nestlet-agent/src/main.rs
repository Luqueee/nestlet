use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

mod exec_observer;
mod process;
mod workspace;

use nestlet_protocol::{
    READY, TRANSITION, VERSION,
    v1::{
        NegotiateRequest, NegotiateResponse, StartRequest, StopRequest, StopResponse,
        control_server::{Control, ControlServer},
    },
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, unix::AsyncFd};
use tokio_stream::StreamExt;
use tonic::{
    Request, Response, Status,
    transport::{Server, server::Connected},
};

struct Port(AsyncFd<File>);
impl Connected for Port {
    type ConnectInfo = ();
    fn connect_info(&self) {}
}
impl AsyncRead for Port {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            let mut ready = std::task::ready!(self.0.poll_read_ready(cx))?;
            match ready.try_io(|inner| {
                let bytes = buf.initialize_unfilled();
                // The descriptor remains owned by AsyncFd for the duration of this call.
                let n = unsafe {
                    libc::read(
                        inner.get_ref().as_raw_fd(),
                        bytes.as_mut_ptr().cast(),
                        bytes.len(),
                    )
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(Ok(n)) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(e)) => return Poll::Ready(Err(e)),
                Err(_) => continue,
            }
        }
    }
}
impl AsyncWrite for Port {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let mut ready = std::task::ready!(self.0.poll_write_ready(cx))?;
            match ready.try_io(|inner| {
                // The descriptor remains owned by AsyncFd for the duration of this call.
                let n = unsafe {
                    libc::write(inner.get_ref().as_raw_fd(), buf.as_ptr().cast(), buf.len())
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(result) => return Poll::Ready(result),
                Err(_) => continue,
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[derive(Default)]
struct ControlService {
    processes: Arc<process::Processes>,
}
#[tonic::async_trait]
impl Control for ControlService {
    type StartStream = process::ProcessStream;

    async fn start(
        &self,
        request: Request<StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        let events = self
            .processes
            .start(request.into_inner())
            .await
            .map_err(|status| *status)?;
        Ok(Response::new(events))
    }

    async fn stop(&self, request: Request<StopRequest>) -> Result<Response<StopResponse>, Status> {
        Ok(Response::new(
            self.processes
                .stop(request.into_inner().id)
                .await
                .map_err(|status| *status)?,
        ))
    }

    async fn negotiate(
        &self,
        request: Request<NegotiateRequest>,
    ) -> Result<Response<NegotiateResponse>, Status> {
        if request.into_inner().version != VERSION {
            return Err(Status::failed_precondition("unsupported control version"));
        }
        Ok(Response::new(NegotiateResponse { version: VERSION }))
    }
}

#[derive(Default)]
struct WorkspaceControlService {
    processes: Arc<process::Processes>,
}

struct WorkspaceStream(process::ProcessStream);

impl tokio_stream::Stream for WorkspaceStream {
    type Item = Result<nestlet_protocol::v2::ProcessEvent, Status>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match Pin::new(&mut self.0).poll_next(cx) {
            Poll::Ready(Some(Ok(event))) => {
                use nestlet_protocol::{v1, v2};
                let event = event.event.map(|event| match event {
                    v1::process_event::Event::Started(v) => {
                        v2::process_event::Event::Started(v2::Started { id: v.id })
                    }
                    v1::process_event::Event::Stdout(v) => v2::process_event::Event::Stdout(v),
                    v1::process_event::Event::Stderr(v) => v2::process_event::Event::Stderr(v),
                    v1::process_event::Event::OutputFailure(v) => {
                        v2::process_event::Event::OutputFailure(v)
                    }
                    v1::process_event::Event::Exited(v) => {
                        v2::process_event::Event::Exited(v2::Exited {
                            outcome: v.outcome.map(|outcome| match outcome {
                                v1::exited::Outcome::Code(v) => v2::exited::Outcome::Code(v),
                                v1::exited::Outcome::Signal(v) => v2::exited::Outcome::Signal(v),
                            }),
                        })
                    }
                });
                Poll::Ready(Some(Ok(v2::ProcessEvent { event })))
            }
            Poll::Ready(Some(Err(error))) => Poll::Ready(Some(Err(error))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[tonic::async_trait]
impl nestlet_protocol::v2::control_server::Control for WorkspaceControlService {
    type RunStream = Self::StartStream;

    type StartStream = Pin<
        Box<
            dyn tokio_stream::Stream<Item = Result<nestlet_protocol::v2::ProcessEvent, Status>>
                + Send,
        >,
    >;

    async fn negotiate(
        &self,
        request: Request<nestlet_protocol::v2::NegotiateRequest>,
    ) -> Result<Response<nestlet_protocol::v2::NegotiateResponse>, Status> {
        if request.into_inner().version != 2 {
            return Err(Status::failed_precondition(
                "unsupported workspace control version",
            ));
        }
        Ok(Response::new(nestlet_protocol::v2::NegotiateResponse {
            version: 2,
            proxy_env: true,
            initialize_dns: true,
            foreground: true,
            guest_statistics: true,
        }))
    }

    async fn initialize_dns(
        &self,
        request: Request<nestlet_protocol::v2::InitializeDnsRequest>,
    ) -> Result<Response<nestlet_protocol::v2::InitializeDnsResponse>, Status> {
        let resolver = workspace::dns_resolver(&request.into_inner())
            .map_err(|_| Status::invalid_argument("invalid IPv4 resolver"))?;
        tokio::task::spawn_blocking(move || workspace::initialize_dns(resolver))
            .await
            .map_err(|e| Status::internal(format!("DNS initialization task: {e}")))?
            .map_err(|e| Status::failed_precondition(format!("DNS initialization: {e}")))?;
        Ok(Response::new(
            nestlet_protocol::v2::InitializeDnsResponse {},
        ))
    }

    async fn start(
        &self,
        request: Request<nestlet_protocol::v2::StartRequest>,
    ) -> Result<Response<Self::StartStream>, Status> {
        let context = tokio::task::spawn_blocking(move || workspace::prepare(request.into_inner()))
            .await
            .map_err(|e| Status::internal(format!("workspace preparation task: {e}")))?
            .map_err(|e| Status::invalid_argument(format!("workspace context: {e}")))?;
        let stream = self
            .processes
            .start_workspace(context)
            .await
            .map_err(|e| *e)?;
        Ok(Response::new(Box::pin(WorkspaceStream(stream))))
    }

    async fn run(
        &self,
        request: Request<tonic::Streaming<nestlet_protocol::v2::RunInput>>,
    ) -> Result<Response<Self::RunStream>, Status> {
        use nestlet_protocol::v2::run_input::Input;
        let mut input = request.into_inner();
        let start = match input.message().await? {
            Some(nestlet_protocol::v2::RunInput {
                input: Some(Input::Start(start)),
            }) => start,
            _ => return Err(Status::invalid_argument("first input must be start")),
        };
        let request = start
            .process
            .ok_or_else(|| Status::invalid_argument("process is required"))?;
        if request.ignore_output {
            return Err(Status::invalid_argument(
                "foreground output cannot be ignored",
            ));
        }
        if start
            .terminal
            .as_ref()
            .is_some_and(|size| !process::valid_size(size))
        {
            return Err(Status::invalid_argument("invalid terminal size"));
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
        Ok(Response::new(Box::pin(WorkspaceStream(stream))))
    }

    async fn stop(
        &self,
        request: Request<nestlet_protocol::v2::StopRequest>,
    ) -> Result<Response<nestlet_protocol::v2::StopResponse>, Status> {
        let result = self
            .processes
            .stop(request.into_inner().id)
            .await
            .map_err(|e| *e)?;
        Ok(Response::new(nestlet_protocol::v2::StopResponse {
            confirmed: result.confirmed,
        }))
    }
}

fn find_port() -> io::Result<Option<PathBuf>> {
    let ports = match fs::read_dir("/sys/class/virtio-ports") {
        Ok(ports) => ports,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    for port in ports {
        let port = port?;
        let name = match fs::read_to_string(port.path().join("name")) {
            Ok(name) => name,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if name == "nestlet.control\n" {
            let device = PathBuf::from("/dev").join(port.file_name());
            if device.exists() {
                return Ok(Some(device));
            }
        }
    }
    Ok(None)
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let device = loop {
        if let Some(device) = find_port()? {
            break device;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(device)?;
    // The guest virtio port is a stable nonblocking descriptor owned by File.
    let mut port = Port(unsafe { AsyncFd::register(file)? });
    port.write_all(READY).await?;
    let mut transition = [0; TRANSITION.len()];
    port.read_exact(&mut transition).await?;
    if transition != TRANSITION {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "invalid control transition").into(),
        );
    }
    let incoming = tokio_stream::once(Ok::<_, io::Error>(port)).chain(tokio_stream::pending());
    let processes = Arc::new(process::Processes::default());
    Server::builder()
        .add_service(ControlServer::new(ControlService {
            processes: processes.clone(),
        }))
        .add_service(nestlet_protocol::v2::control_server::ControlServer::new(
            WorkspaceControlService { processes },
        ))
        .serve_with_incoming(incoming)
        .await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("nestlet agent: {error}");
        std::process::exit(1);
    }
}
