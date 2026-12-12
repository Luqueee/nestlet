use std::io::{self, Write};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::Duration;

use nestlet_protocol::v1::{self, process_event::Event};
use tonic::transport::Channel;

use crate::control::GuestControl;

/// Explicit execution inside the attached workspace filesystem.
pub struct WorkspaceProcessRequest {
    /// Executable and arguments; no image command is applied.
    pub argv: Vec<String>,
    /// Override the image working directory, if present.
    pub cwd: Option<String>,
    /// Environment overrides applied after image defaults.
    pub env: Vec<(String, String)>,
    /// Override the image user, if present.
    pub user: Option<String>,
    /// Inject workspace proxy settings unless explicitly supplied.
    pub use_proxy: bool,
}

/// Explicit process context. No shell is invoked by the runtime.
pub struct ProcessRequest {
    /// Executable followed by its arguments; must not be empty.
    pub argv: Vec<String>,
    /// Guest working directory.
    pub cwd: String,
    /// Explicit environment entries passed to the guest agent.
    pub env: Vec<(String, String)>,
    /// Inject workspace proxy settings unless an explicit case variant exists.
    pub use_proxy: bool,
}

impl std::fmt::Debug for ProcessRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessRequest")
            .field("argv", &self.argv)
            .field("cwd", &self.cwd)
            .field("env", &"[REDACTED]")
            .field("use_proxy", &self.use_proxy)
            .finish()
    }
}

/// A byte sink invoked in stream order; errors mark output incomplete.
pub type OutputCallback = Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>;

/// Byte sinks configured before starting an execution.
#[derive(Default)]
pub enum LogMode {
    /// Forward stdout and stderr to their respective host streams.
    #[default]
    Inherit,
    /// Ask the guest to discard both streams without transmitting them.
    Ignore,
    /// Deliver bytes to separate sinks in stream order. An error or panic
    /// makes output incomplete and requests termination of this execution.
    Callbacks {
        /// Receives stdout chunks, including arbitrary non-UTF-8 bytes.
        stdout: OutputCallback,
        /// Receives stderr chunks, including arbitrary non-UTF-8 bytes.
        stderr: OutputCallback,
    },
}

/// Confirmed guest process termination, without interpreting shell conventions.
#[derive(Debug, PartialEq, Eq)]
pub enum ExitStatus {
    /// Normal exit code.
    Code(i32),
    /// Termination by Unix signal.
    Signal(i32),
}

/// Result of observing a process. Only `Exited` confirms complete output.
#[derive(Debug, PartialEq, Eq)]
pub enum ProcessOutcome {
    /// Confirmed exit after all output was delivered.
    Exited(ExitStatus),
    /// The agent or a local sink reported incomplete output.
    OutputFailure(String),
    /// The stream ended without a confirmed complete outcome.
    Uncertain(String),
}

/// An independently observed guest execution; dropping it requests termination.
pub struct Process {
    id: u64,
    channel: Channel,
    runtime: tokio::runtime::Handle,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    result: mpsc::Receiver<ProcessOutcome>,
    slot: Arc<Slot>,
    protect_diagnostics: bool,
}

impl Process {
    /// Return the guest-assigned execution identifier, scoped to this control connection.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Request termination within `timeout`. `Ok(true)` confirms that the
    /// process-group leader was reaped and signalling the group reported no
    /// errors; it does not confirm that every descendant has disappeared.
    /// Descendants may remain, for example in uninterruptible sleep, and those
    /// that leave the group are outside the agent's termination scope.
    /// `Ok(false)`, timeout, a concurrent stop and transport errors do not
    /// establish termination. Stop applies only to this owned execution.
    /// Dropping the handle requests a best-effort stop with a five-second RPC
    /// deadline; that unobserved request does not confirm termination.
    pub fn stop(&self, timeout: Duration) -> io::Result<bool> {
        stop(
            &self.runtime,
            self.channel.clone(),
            self.id,
            timeout,
            self.slot.clone(),
            self.protect_diagnostics,
        )
    }

    /// Wait for observation to finish. A slow sink can delay this call. On
    /// output failure the runtime requests a best-effort stop; the failure does
    /// not confirm whether the guest process terminated.
    pub fn wait(mut self) -> ProcessOutcome {
        let result = self
            .result
            .recv()
            .unwrap_or_else(|_| ProcessOutcome::Uncertain("process observer stopped".into()));
        self.cancel.take();
        result
    }
}

impl Process {
    /// Like [`Self::wait`] but gives up after `timeout`, keeping the handle so
    /// the caller can still [`Self::stop`] it. `None` means still running.
    pub(crate) fn wait_deadline(&mut self, timeout: Duration) -> Option<ProcessOutcome> {
        let outcome = match self.result.recv_timeout(timeout) {
            Ok(outcome) => outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => return None,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                ProcessOutcome::Uncertain("process observer stopped".into())
            }
        };
        self.cancel.take();
        Some(outcome)
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if self.cancel.take().is_some() {
            request_stop(
                &self.runtime,
                self.channel.clone(),
                self.id,
                self.slot.clone(),
            );
        }
    }
}

async fn stop_rpc(
    channel: Channel,
    id: u64,
) -> Result<tonic::Response<v1::StopResponse>, Box<tonic::Status>> {
    let mut client = tonic::client::Grpc::new(channel);
    client.ready().await.map_err(|error| {
        Box::new(tonic::Status::unknown(format!(
            "control not ready: {error}"
        )))
    })?;
    client
        .unary(
            tonic::Request::new(v1::StopRequest { id }),
            tonic::codegen::http::uri::PathAndQuery::from_static(
                "/nestlet.control.v1.Control/Stop",
            ),
            tonic::codec::ProstCodec::default(),
        )
        .await
        .map_err(Box::new)
}

fn request_stop(runtime: &tokio::runtime::Handle, channel: Channel, id: u64, slot: Arc<Slot>) {
    if slot.stopping.swap(true, Ordering::AcqRel) {
        return;
    }
    runtime.spawn(async move {
        let _ = tokio::time::timeout(Duration::from_secs(5), stop_rpc(channel, id)).await;
        slot.stopping.store(false, Ordering::Release);
    });
}

fn stop(
    runtime: &tokio::runtime::Handle,
    channel: Channel,
    id: u64,
    timeout: Duration,
    slot: Arc<Slot>,
    protect_diagnostics: bool,
) -> io::Result<bool> {
    if slot.stopping.swap(true, Ordering::AcqRel) {
        return Err(io::Error::other(
            "termination uncertain: stop already pending",
        ));
    }
    let (tx, rx) = mpsc::sync_channel(1);
    runtime.spawn(async move {
        let result = tokio::time::timeout(timeout, stop_rpc(channel, id)).await;
        slot.stopping.store(false, Ordering::Release);
        let _ = tx.send(match result {
            Ok(Ok(response)) => Ok(response.into_inner().confirmed),
            Ok(Err(error)) => Err(io::Error::other(format!(
                "termination uncertain: {}",
                diagnostic_status(*error, protect_diagnostics)
            ))),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "termination uncertain: stop timed out",
            )),
        });
    });
    rx.recv_timeout(timeout).unwrap_or_else(|error| {
        Err(match error {
            mpsc::RecvTimeoutError::Timeout => io::Error::new(
                io::ErrorKind::TimedOut,
                "termination uncertain: stop timed out",
            ),
            mpsc::RecvTimeoutError::Disconnected => {
                io::Error::other("termination uncertain: control worker stopped")
            }
        })
    })
}

struct Slot {
    count: Arc<AtomicUsize>,
    stopping: std::sync::atomic::AtomicBool,
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
fn start(
    control: &GuestControl,
    request: ProcessRequest,
    logs: LogMode,
    timeout: Duration,
) -> io::Result<Process> {
    start_with_proxy(control, request, None, logs, timeout)
}

pub(crate) fn start_with_proxy(
    control: &GuestControl,
    request: ProcessRequest,
    proxy: Option<&crate::ProxyConfig>,
    logs: LogMode,
    timeout: Duration,
) -> io::Result<Process> {
    start_inner(control, request, None, proxy, logs, timeout)
}

pub(crate) fn start_workspace_with_proxy(
    control: &GuestControl,
    request: WorkspaceProcessRequest,
    proxy: Option<&crate::ProxyConfig>,
    logs: LogMode,
    timeout: Duration,
) -> io::Result<Process> {
    let cwd = request.cwd.clone();
    let user = request.user;
    start_inner(
        control,
        ProcessRequest {
            argv: request.argv,
            cwd: cwd.clone().unwrap_or_default(),
            env: request.env,
            use_proxy: request.use_proxy,
        },
        Some((cwd, user)),
        proxy,
        logs,
        timeout,
    )
}

fn start_inner(
    control: &GuestControl,
    mut request: ProcessRequest,
    workspace: Option<(Option<String>, Option<String>)>,
    proxy: Option<&crate::ProxyConfig>,
    logs: LogMode,
    timeout: Duration,
) -> io::Result<Process> {
    let mut proxy_env = Vec::new();
    if let Some(proxy) = proxy.filter(|_| request.use_proxy) {
        for (upper, lower, value) in [
            ("HTTP_PROXY", "http_proxy", &proxy.http),
            ("HTTPS_PROXY", "https_proxy", &proxy.https),
            ("NO_PROXY", "no_proxy", &proxy.no_proxy),
        ] {
            if let Some(value) = value
                && !request
                    .env
                    .iter()
                    .any(|(key, _)| key.eq_ignore_ascii_case(upper))
            {
                if workspace.is_some() {
                    proxy_env.push((upper.to_owned(), value.clone()));
                    proxy_env.push((lower.to_owned(), value.clone()));
                } else {
                    request.env.push((upper.into(), value.clone()));
                    request.env.push((lower.into(), value.clone()));
                }
            }
        }
    }
    let needs_proxy_semantics = request.env.iter().chain(&proxy_env).any(|(key, _)| {
        ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"]
            .iter()
            .any(|name| key.eq_ignore_ascii_case(name))
    });
    let protect_diagnostics = request.env.iter().chain(&proxy_env).any(|(key, value)| {
        !value.is_empty()
            && ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"]
                .iter()
                .any(|name| key.eq_ignore_ascii_case(name))
    });
    if request.argv.is_empty() || request.argv[0].is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "executable is required",
        ));
    }
    let (channel, runtime) = control
        .connection
        .as_ref()
        .ok_or_else(|| io::Error::other("guest control unavailable"))?;
    let deadline = std::time::Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "start timeout is too large"))?;
    control
        .processes
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < 32).then_some(n + 1)
        })
        .map_err(|_| io::Error::other("process observation limit reached"))?;
    let slot = Arc::new(Slot {
        count: control.processes.clone(),
        stopping: std::sync::atomic::AtomicBool::new(false),
    });
    let channel = channel.clone();
    let runtime = runtime.clone();
    let (ack_tx, ack_rx) = mpsc::sync_channel(1);
    let (result_tx, result_rx) = mpsc::sync_channel(1);
    let (cancel, mut cancelled) = tokio::sync::oneshot::channel();
    let request = v1::StartRequest {
        argv: request.argv,
        cwd: request.cwd,
        env: request
            .env
            .into_iter()
            .map(|(key, value)| v1::Env { key, value })
            .collect(),
        ignore_output: matches!(logs, LogMode::Ignore),
    };
    let worker_channel = channel.clone();
    let worker_runtime = runtime.clone();
    let worker_slot = slot.clone();
    std::thread::Builder::new()
        .name("nestlet-process".into())
        .spawn(move || {
            let slot = worker_slot;
            let initial = worker_runtime.block_on(async {
                tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), async {
                    let mut client = tonic::client::Grpc::new(worker_channel.clone());
                    client.ready().await.map_err(|error| {
                        tonic::Status::unknown(format!("control not ready: {error}"))
                    })?;
                    let response: tonic::Response<tonic::codec::Streaming<v1::ProcessEvent>> =
                        if let Some((cwd, user)) = workspace {
                            let negotiation: tonic::Response<
                                nestlet_protocol::v2::NegotiateResponse,
                            > = client
                                .unary(
                                    tonic::Request::new(nestlet_protocol::v2::NegotiateRequest {
                                        version: 2,
                                    }),
                                    tonic::codegen::http::uri::PathAndQuery::from_static(
                                        "/nestlet.control.v2.Control/Negotiate",
                                    ),
                                    tonic::codec::ProstCodec::default(),
                                )
                                .await
                                .map_err(|error| {
                                    if matches!(
                                        error.code(),
                                        tonic::Code::Unimplemented | tonic::Code::NotFound
                                    ) {
                                        tonic::Status::failed_precondition(
                                            "guest does not support workspace execution",
                                        )
                                    } else {
                                        error
                                    }
                                })?;
                            let negotiation = negotiation.into_inner();
                            if negotiation.version != 2 {
                                return Err(tonic::Status::failed_precondition(
                                    "workspace control version mismatch",
                                ));
                            }
                            if needs_proxy_semantics && !negotiation.proxy_env {
                                return Err(tonic::Status::failed_precondition(
                                    "guest does not support workspace proxy defaults",
                                ));
                            }
                            client.ready().await.map_err(|error| {
                                tonic::Status::unknown(format!("control not ready: {error}"))
                            })?;
                            let workspace = nestlet_protocol::v2::StartRequest {
                                root: nestlet_protocol::v2::ProcessRoot::Workspace as i32,
                                argv: request.argv,
                                cwd,
                                env: request
                                    .env
                                    .into_iter()
                                    .map(|v| nestlet_protocol::v2::Env {
                                        key: v.key,
                                        value: v.value,
                                    })
                                    .collect(),
                                user,
                                ignore_output: request.ignore_output,
                                proxy_env: proxy_env
                                    .into_iter()
                                    .map(|(key, value)| nestlet_protocol::v2::Env { key, value })
                                    .collect(),
                            };
                            client
                                .server_streaming(
                                    tonic::Request::new(workspace),
                                    tonic::codegen::http::uri::PathAndQuery::from_static(
                                        "/nestlet.control.v2.Control/Start",
                                    ),
                                    tonic::codec::ProstCodec::default(),
                                )
                                .await?
                        } else {
                            client
                                .server_streaming(
                                    tonic::Request::new(request),
                                    tonic::codegen::http::uri::PathAndQuery::from_static(
                                        "/nestlet.control.v1.Control/Start",
                                    ),
                                    tonic::codec::ProstCodec::default(),
                                )
                                .await?
                        };
                    let mut stream = response.into_inner();
                    let first = stream.message().await?;
                    Ok::<_, tonic::Status>((stream, first))
                })
                .await
            });
            let initial = match initial {
                Ok(result) => result,
                Err(_) => {
                    let _ = ack_tx.send(Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "start acknowledgement timed out; outcome uncertain",
                    )));
                    return;
                }
            };
            let (mut stream, id) = match initial {
                Ok((
                    stream,
                    Some(v1::ProcessEvent {
                        event: Some(Event::Started(started)),
                    }),
                )) => (stream, started.id),
                Ok(_) => {
                    let _ = ack_tx.send(Err(io::Error::other(
                        "start outcome uncertain: missing start acknowledgement",
                    )));
                    return;
                }
                Err(error) => {
                    let description = match error.code() {
                        tonic::Code::InvalidArgument
                        | tonic::Code::ResourceExhausted
                        | tonic::Code::FailedPrecondition => "start rejected",
                        _ => "start outcome uncertain",
                    };
                    let detail = diagnostic_status(error, protect_diagnostics);
                    let _ = ack_tx.send(Err(io::Error::other(format!("{description}: {detail}"))));
                    return;
                }
            };
            if ack_tx.send(Ok(id)).is_err() {
                request_stop(&worker_runtime, worker_channel, id, slot.clone());
                return;
            }
            let mut logs = logs;
            let outcome = loop {
                let next = worker_runtime.block_on(async {
                    tokio::select! {
                        _ = &mut cancelled => None,
                        message = stream.message() => Some(message),
                    }
                });
                match next {
                    None => break ProcessOutcome::Uncertain("observation abandoned".into()),
                    Some(Ok(Some(v1::ProcessEvent {
                        event: Some(Event::Stdout(bytes)),
                    }))) => {
                        if let Err(error) = deliver(&mut logs, true, &bytes) {
                            request_stop(&worker_runtime, worker_channel.clone(), id, slot.clone());
                            break ProcessOutcome::OutputFailure(error);
                        }
                    }
                    Some(Ok(Some(v1::ProcessEvent {
                        event: Some(Event::Stderr(bytes)),
                    }))) => {
                        if let Err(error) = deliver(&mut logs, false, &bytes) {
                            request_stop(&worker_runtime, worker_channel.clone(), id, slot.clone());
                            break ProcessOutcome::OutputFailure(error);
                        }
                    }
                    Some(Ok(Some(v1::ProcessEvent {
                        event: Some(Event::Exited(exited)),
                    }))) => {
                        break match exited.outcome {
                            Some(v1::exited::Outcome::Code(code)) => {
                                ProcessOutcome::Exited(ExitStatus::Code(code))
                            }
                            Some(v1::exited::Outcome::Signal(signal)) => {
                                ProcessOutcome::Exited(ExitStatus::Signal(signal))
                            }
                            None => ProcessOutcome::Uncertain("exit missing outcome".into()),
                        };
                    }
                    Some(Ok(Some(v1::ProcessEvent {
                        event: Some(Event::OutputFailure(error)),
                    }))) => {
                        request_stop(&worker_runtime, worker_channel.clone(), id, slot.clone());
                        break ProcessOutcome::OutputFailure(if protect_diagnostics {
                            "guest output failure (diagnostic suppressed)".into()
                        } else {
                            error
                        });
                    }
                    Some(Err(error)) => {
                        let detail = diagnostic_status(error, protect_diagnostics);
                        break ProcessOutcome::Uncertain(format!("control stream lost: {detail}"));
                    }
                    Some(Ok(None)) => {
                        break ProcessOutcome::Uncertain("control stream ended before exit".into());
                    }
                    _ => break ProcessOutcome::Uncertain("invalid process event".into()),
                }
            };
            drop(slot);
            let _ = result_tx.send(outcome);
        })?;
    let id = ack_rx.recv_timeout(timeout).map_err(|error| match error {
        mpsc::RecvTimeoutError::Timeout => io::Error::new(
            io::ErrorKind::TimedOut,
            "start acknowledgement timed out; outcome uncertain",
        ),
        mpsc::RecvTimeoutError::Disconnected => {
            io::Error::other("start observer stopped; outcome uncertain")
        }
    })??;
    Ok(Process {
        id,
        channel,
        runtime,
        cancel: Some(cancel),
        result: result_rx,
        slot,
        protect_diagnostics,
    })
}

fn diagnostic_status(error: tonic::Status, protect_diagnostics: bool) -> String {
    if protect_diagnostics {
        format!("{:?} (remote diagnostic suppressed)", error.code())
    } else {
        error.to_string()
    }
}

#[cfg(test)]
#[path = "../tests/unit/process.rs"]
mod tests;

fn deliver(logs: &mut LogMode, stdout: bool, bytes: &[u8]) -> Result<(), String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match logs {
        LogMode::Ignore => Ok(()),
        LogMode::Inherit if stdout => io::stdout().lock().write_all(bytes),
        LogMode::Inherit => io::stderr().lock().write_all(bytes),
        LogMode::Callbacks { stdout: sink, .. } if stdout => sink(bytes),
        LogMode::Callbacks { stderr: sink, .. } => sink(bytes),
    }))
    .map_err(|_| "output callback panicked".to_string())?
    .map_err(|error| format!("output sink failed: {error}"))
}
