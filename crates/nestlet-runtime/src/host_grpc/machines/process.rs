//! `RunMachineProcess`: one interactive process of a running machine, streamed both ways.
//!
//! The process lives in the guest; this side relays input and output, and the stream is its
//! lifetime: ending or cancelling it ends the process (the guest agent kills it when its
//! stream goes away). A machine that stops, restarts, is sealed or destroyed ends its
//! processes first and waits until their streams are gone, so that the power off never races
//! a process this host is still relaying.
use std::{pin::Pin, sync::Condvar};

use super::*;
use nestlet_protocol::v3 as guest;
use tokio::sync::{mpsc, watch};
use tokio_stream::{Stream, StreamExt, wrappers::ReceiverStream};

const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// Messages queued each way: a slow reader stalls the guest instead of growing a buffer.
const QUEUE: usize = 4;
/// The guest agent's input frame.
const STDIN_FRAME: usize = 8192;
/// One stdin message; it is split into frames.
const MAX_STDIN: usize = 1024 * 1024;
/// Processes attached to one machine at once: the guest runs 32, and as many may have ended
/// with output their client has not read. This host holds up to 2 MiB of each.
pub(super) const MAX_ATTACHED: usize = 64;
/// How long a stopping machine waits for its processes to end and be confirmed ended.
pub(super) const JOIN: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(10)
};
/// How long the guest has to confirm a process ended, and how long a process whose start was
/// not yet seen is waited for once its machine is stopping.
const STOP_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(5)
};
/// The agent's fixed text for a command that exited while its output stayed open: another process
/// holds it or, with an agent up to 0.7.13, the client read too slowly.
const OUTPUT_NOT_ENDED: &str = "output incomplete: inherited pipe remained open";
const MAX_ARGS: usize = 1024;
const MAX_STRING: usize = 16384;
const MAX_REQUEST: usize = 65536;
const MAX_USER: usize = 256;

pub(in crate::host_grpc) type Events =
    Pin<Box<dyn Stream<Item = Result<guest::ProcessEvent, Status>> + Send>>;

/// How a running machine's guest runs foreground processes.
#[tonic::async_trait]
pub(in crate::host_grpc) trait ProcessHost: Send + Sync {
    /// Whether processes run in the guest's own root rather than an image's.
    fn guest_root(&self) -> bool;
    /// Opens the guest's side: `input` starts with the start message, and the events come back.
    ///
    /// `guest_statistics` is what the start message asked: the process runs isolated, with the
    /// guest's statistics. A guest that cannot do so refuses.
    async fn run(
        &self,
        input: mpsc::Receiver<guest::RunInput>,
        guest_statistics: bool,
    ) -> Result<Events, Box<Status>>;
    /// Ends process `id` of the guest and returns whether the guest confirmed that it has been
    /// reaped. `false` means the outcome is uncertain, not that it is alive.
    async fn stop(&self, id: u64) -> bool;
}

/// What the guest's answer to `Stop` proves. `NOT_FOUND` counts only for an id the guest itself
/// announced: the agent forgets a process after it has reaped it.
pub(super) fn stop_confirmed(answer: Result<guest::StopResponse, Status>) -> bool {
    match answer {
        Ok(response) => response.confirmed,
        Err(status) => status.code() == Code::NotFound,
    }
}

/// A booted guest's foreground processes.
pub(super) struct GuestProcesses {
    pub(super) session: Arc<crate::control::GuestSession>,
    /// An image machine runs processes in the image's root; a system disk, in the guest's own.
    pub(super) image: bool,
}

#[tonic::async_trait]
impl ProcessHost for GuestProcesses {
    fn guest_root(&self) -> bool {
        !self.image
    }

    async fn run(
        &self,
        input: mpsc::Receiver<guest::RunInput>,
        guest_statistics: bool,
    ) -> Result<Events, Box<Status>> {
        use guest::Capability::{Foreground, GuestForeground, GuestStatistics, WorkspaceRoot};
        let mut needed = if self.image {
            vec![
                (WorkspaceRoot, "workspace_root"),
                (Foreground, "foreground"),
            ]
        } else {
            vec![
                (Foreground, "foreground"),
                (GuestForeground, "guest_foreground"),
            ]
        };
        if guest_statistics {
            needed.push((GuestStatistics, "guest_statistics"));
        }
        for (capability, name) in needed {
            if !self.session.supports(capability) {
                return Err(reason::status(
                    Code::FailedPrecondition,
                    ErrorReason::UnsupportedCapability,
                    "the machine's guest cannot run processes",
                    &[("capability", name)],
                )
                .into());
            }
        }
        let events = if self.image {
            crate::foreground::run(&self.session, input, guest_statistics, false).await?
        } else {
            crate::foreground::run_guest(&self.session, input).await?
        };
        Ok(Box::pin(events))
    }

    async fn stop(&self, id: u64) -> bool {
        let mut client = guest::control_client::ControlClient::new(self.session.channel.clone());
        match tokio::time::timeout(STOP_WAIT, client.stop(guest::StopRequest { id })).await {
            Ok(answer) => stop_confirmed(answer.map(tonic::Response::into_inner)),
            Err(_) => false,
        }
    }
}

/// The processes of one machine. Closed while the machine is not running.
pub(super) struct Procs {
    stop: watch::Sender<bool>,
    count: Mutex<Count>,
    ended: Condvar,
}

#[derive(Default)]
struct Count {
    live: usize,
    /// Processes that ended without the guest confirming it, so that one may still be running.
    unconfirmed: usize,
}

/// Why the processes of a machine are not all known to be gone.
#[derive(Debug, PartialEq)]
pub(super) enum JoinError {
    /// Streams of this many processes did not end in time.
    Stuck(usize),
    /// This many ended without a confirmation from the guest; only the end of the VM settles it.
    Unconfirmed(usize),
}

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stuck(n) => write!(f, "{n} machine process(es) did not end"),
            Self::Unconfirmed(n) => {
                write!(
                    f,
                    "{n} machine process(es) ended without the guest confirming it"
                )
            }
        }
    }
}

impl Default for Procs {
    fn default() -> Self {
        Self {
            stop: watch::channel(false).0,
            count: Mutex::default(),
            ended: Condvar::new(),
        }
    }
}

/// Resolves once the machine's processes must end. Its own function so that the watch borrow
/// never lives across a caller's await.
pub(super) async fn stopping(stopped: &mut watch::Receiver<bool>) {
    let _ = stopped.wait_for(|stopped| *stopped).await;
}

/// A registered process; the machine waits for it to be dropped before it powers off.
pub(super) struct Live {
    procs: Arc<Procs>,
    pub(super) stopped: watch::Receiver<bool>,
    /// The guest confirmed that the process is gone, or never had it. Without this a drop
    /// leaves the machine unable to be sealed or stopped until its VM has ended.
    confirmed: bool,
}

impl Live {
    pub(super) fn confirm(&mut self) {
        self.confirmed = true;
    }

    pub(super) fn is_confirmed(&self) -> bool {
        self.confirmed
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let mut count = self.procs.count.lock().unwrap();
        count.live -= 1;
        count.unconfirmed += usize::from(!self.confirmed);
        drop(count);
        self.procs.ended.notify_all();
    }
}

impl Procs {
    pub(super) fn register(self: &Arc<Self>) -> Result<Live, Status> {
        let mut count = self.count.lock().unwrap();
        if *self.stop.borrow() {
            return Err(reason::aborted("the machine is stopping"));
        }
        if count.live >= MAX_ATTACHED {
            return Err(reason::resource_exhausted(
                "too many processes are attached to the machine; read or end one",
            ));
        }
        count.live += 1;
        Ok(Live {
            procs: self.clone(),
            stopped: self.stop.subscribe(),
            confirmed: false,
        })
    }

    /// Refuses new processes, tells the running ones to end and waits until they have, each
    /// confirmed by the guest. The error says what is not known.
    pub(super) fn close_and_join(&self, wait: Duration) -> Result<(), JoinError> {
        let count = self.count.lock().unwrap();
        self.stop.send_replace(true);
        let (count, _) = self
            .ended
            .wait_timeout_while(count, wait, |count| count.live > 0)
            .unwrap();
        match (count.live, count.unconfirmed) {
            (0, 0) => Ok(()),
            (0, n) => Err(JoinError::Unconfirmed(n)),
            (n, _) => Err(JoinError::Stuck(n)),
        }
    }

    /// The VM has ended, which ends whatever ran in it: nothing is unconfirmed any more.
    pub(super) fn vm_ended(&self) {
        self.count.lock().unwrap().unconfirmed = 0;
    }

    /// Accepts processes again, after a boot.
    pub(super) fn reopen(&self) {
        self.stop.send_replace(false);
    }
}

impl Slot {
    /// Ends the machine's processes before its guest goes away, and sees the guest confirm it.
    /// Processes not confirmed ended leave the machine CLEANUP_FAILED with its guest untouched,
    /// which only a destroy that ends the VM settles; `vm_gone` says the VM already has.
    pub(super) fn close_processes(&self, vm_gone: bool) -> Result<(), Status> {
        match self.procs.close_and_join(JOIN) {
            Ok(()) => Ok(()),
            Err(JoinError::Unconfirmed(_)) if vm_gone => {
                self.procs.vm_ended();
                Ok(())
            }
            Err(error) => {
                self.set(MachineState::CleanupFailed, error.to_string());
                Err(reason::internal(error.to_string()))
            }
        }
    }
}

fn invalid(message: &'static str) -> Status {
    reason::invalid_argument(message)
}

/// The shape of a start message, before the machine is looked at.
pub(super) fn validate(start: &wire::ProcessStart) -> Result<(), Status> {
    let env_size: usize = start.env.iter().map(|e| e.key.len() + e.value.len()).sum();
    let keys: BTreeSet<_> = start.env.iter().map(|e| &e.key).collect();
    if start.machine_id.is_empty()
        || start.argv.is_empty()
        || start.argv[0].is_empty()
        || start.argv.len() > MAX_ARGS
        || start
            .argv
            .iter()
            .any(|arg| arg.len() > MAX_STRING || arg.contains('\0'))
        || start.env.len() > MAX_ARGS
        || keys.len() != start.env.len()
        || start.env.iter().any(|e| {
            e.key.is_empty()
                || e.key.len() > MAX_STRING
                || e.value.len() > MAX_STRING
                || e.key.contains(['\0', '='])
                || e.value.contains('\0')
        })
        || start.cwd.len() > MAX_STRING
        || start.cwd.contains('\0')
        || !(start.cwd.is_empty() || start.cwd.starts_with('/'))
        || start.user.len() > MAX_USER
        || start.user.contains('\0')
    {
        return Err(invalid("invalid process"));
    }
    if start.machine_id.len()
        + start.argv.iter().map(String::len).sum::<usize>()
        + env_size
        + start.cwd.len()
        > MAX_REQUEST
    {
        return Err(invalid("process request too large"));
    }
    if start
        .terminal
        .as_ref()
        .is_some_and(|size| !valid_size(size))
    {
        return Err(invalid("invalid terminal size"));
    }
    Ok(())
}

/// The image's `Entrypoint` and `Cmd` as the argv of `probe`, a start that is otherwise shaped;
/// shared by a process start and the primary workload's.
pub(super) async fn image_default_argv(
    inner: &Arc<Inner>,
    digest: &str,
    probe: &wire::ProcessStart,
    guard: Option<StreamGuard>,
) -> Result<Vec<String>, Status> {
    let (catalog, digest) = (inner.clone(), digest.to_owned());
    let detail = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        catalog.images.inspect(&digest)
    })
    .await
    .map_err(|_| reason::internal("image default task failed"))?
    .map_err(status_of)?;
    let argv = serde_json::from_str(&detail.config_json)
        .ok()
        .and_then(|config| crate::host::default_argv(&config))
        .ok_or_else(|| {
            reason::failed_precondition("the image has no valid nonempty default command")
        })?;
    let resolved = wire::ProcessStart {
        argv: argv.clone(),
        ..probe.clone()
    };
    validate(&resolved)
        .map_err(|_| reason::failed_precondition("the image's default command is not valid"))?;
    Ok(argv)
}

fn valid_size(size: &wire::TerminalSize) -> bool {
    (1..=65535).contains(&size.rows) && (1..=65535).contains(&size.cols)
}

/// What the guest is asked to run. A system disk has no image defaults, so it gets the same
/// directory and `PATH` as a unary command; an image keeps its own.
fn guest_start(
    start: wire::ProcessStart,
    guest_root: bool,
    guest_statistics: bool,
) -> guest::RunInput {
    let mut env: Vec<_> = start
        .env
        .into_iter()
        .map(|e| guest::Env {
            key: e.key,
            value: e.value,
        })
        .collect();
    let (root, cwd) = if guest_root {
        if !env.iter().any(|e| e.key == "PATH") {
            env.push(guest::Env {
                key: "PATH".into(),
                value: GUEST_PATH.into(),
            });
        }
        (
            guest::ProcessRoot::Guest,
            Some(if start.cwd.is_empty() {
                "/".to_owned()
            } else {
                start.cwd
            }),
        )
    } else {
        (
            guest::ProcessRoot::Workspace,
            Some(start.cwd).filter(|cwd| !cwd.is_empty()),
        )
    };
    guest::RunInput {
        input: Some(guest::run_input::Input::Start(guest::RunStart {
            process: Some(guest::StartRequest {
                root: root as i32,
                argv: start.argv,
                cwd,
                env,
                user: Some(start.user).filter(|user| !user.is_empty()),
                ignore_output: false,
                proxy_env: Vec::new(),
            }),
            stdin: start.stdin,
            terminal: start.terminal.map(|size| guest::TerminalSize {
                rows: size.rows,
                cols: size.cols,
            }),
            guest_statistics,
        })),
    }
}

/// A guest's refusal, with its code but not its text.
pub(super) fn guest_status(status: &Status) -> Status {
    match status.code() {
        Code::InvalidArgument => {
            invalid("the guest rejected the process: its user, directory or environment")
        }
        Code::ResourceExhausted => reason::resource_exhausted("the guest runs too many processes"),
        Code::DeadlineExceeded => reason::status(
            Code::DeadlineExceeded,
            ErrorReason::DeadlineExceeded,
            "the guest did not start the process in time",
            &[],
        ),
        Code::FailedPrecondition => reason::status(
            Code::FailedPrecondition,
            ErrorReason::UnsupportedCapability,
            "the guest cannot run this process",
            &[("capability", "foreground")],
        ),
        _ => reason::unavailable("the guest could not start the process"),
    }
}

/// Registers a process on a running machine and returns how to reach its guest. The machine's
/// lock is held only for this.
pub(super) async fn begin(
    slot: &Arc<Slot>,
    guard: Option<StreamGuard>,
) -> Result<(Arc<dyn ProcessHost>, Live), Status> {
    let slot = slot.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let mut owned = slot.resources.lock().unwrap();
        slot.reconcile(&mut owned)?;
        let host = owned
            .instance
            .as_ref()
            .expect("a running machine has its instance")
            .processes()
            .map(|host| slot.faults.processes(host))
            .map_err(|_| {
                reason::status(
                    Code::FailedPrecondition,
                    ErrorReason::UnsupportedCapability,
                    "the machine's guest cannot run processes",
                    &[("capability", "foreground")],
                )
            })?;
        Ok((host, slot.procs.register()?))
    })
    .await
    .map_err(|_| reason::internal("process start task failed"))?
}

/// Forwards the client's input to the guest until the client ends it or breaks the protocol;
/// `Some` is the failure to report.
async fn forward_input<S>(
    mut input: S,
    tx: mpsc::Sender<guest::RunInput>,
    stdin: bool,
    terminal: bool,
) -> Option<Status>
where
    S: Stream<Item = Result<wire::RunMachineProcessRequest, Status>> + Unpin,
{
    use wire::run_machine_process_request::Message;
    let mut eof = false;
    loop {
        let message = match input.next().await {
            Some(Ok(request)) => request.message,
            Some(Err(_)) => return Some(invalid("process input lost")),
            // Closing the request stream is the end of input.
            None if stdin && !eof => Some(Message::Eof(true)),
            None => return None,
        };
        let next = match message {
            Some(Message::Stdin(data)) if stdin && !eof && data.len() <= MAX_STDIN => {
                for chunk in data.chunks(STDIN_FRAME) {
                    let frame = guest::run_input::Input::Stdin(chunk.to_vec());
                    if tx
                        .send(guest::RunInput { input: Some(frame) })
                        .await
                        .is_err()
                    {
                        return None;
                    }
                }
                continue;
            }
            Some(Message::Eof(true)) if stdin && !eof => {
                eof = true;
                guest::run_input::Input::Eof(true)
            }
            Some(Message::Resize(size)) if terminal && valid_size(&size) => {
                guest::run_input::Input::Resize(guest::TerminalSize {
                    rows: size.rows,
                    cols: size.cols,
                })
            }
            _ => return Some(invalid("invalid process input")),
        };
        if tx
            .send(guest::RunInput { input: Some(next) })
            .await
            .is_err()
        {
            return None;
        }
    }
}

/// The reply for a guest that went away mid-process: a guest the VM of which exited is a
/// stopped machine, as for a unary command; any other loss is the guest's.
pub(super) async fn lost(slot: Arc<Slot>, guard: Option<StreamGuard>) -> (Status, bool) {
    let gone = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let end = Instant::now() + EXIT_GRACE;
        loop {
            // A machine in the middle of another operation is that operation's to settle.
            if let Ok(mut owned) = slot.resources.try_lock() {
                if slot.state() != MachineState::Running {
                    return false;
                }
                if slot.reconcile(&mut owned).is_err() {
                    return true;
                }
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    })
    .await
    .unwrap_or(false);
    if gone {
        (reason::failed_precondition("the guest exited"), true)
    } else {
        (reason::unavailable("the guest was lost"), false)
    }
}

fn stopped_while_running() -> Status {
    reason::aborted("the machine stopped, restarted or was destroyed while the process ran")
}

type Output = mpsc::Sender<Result<wire::RunMachineProcessResponse, Status>>;

fn reply(message: wire::run_machine_process_response::Message) -> wire::RunMachineProcessResponse {
    wire::RunMachineProcessResponse {
        message: Some(message),
    }
}

/// Starts the process the first message of `input` asks for, and relays it until it ends.
pub(super) async fn run<S>(
    inner: Arc<Inner>,
    caller: Caller,
    mut input: S,
) -> Result<ReceiverStream<Result<wire::RunMachineProcessResponse, Status>>, Status>
where
    S: Stream<Item = Result<wire::RunMachineProcessRequest, Status>> + Unpin + Send + 'static,
{
    use wire::run_machine_process_request::Message;
    let guard = inner.enter_stream()?;
    let mut shutdown = inner.stream_shutdown.subscribe();
    let first = tokio::select! {
        biased;
        () = stopping(&mut shutdown) => return Err(reason::unavailable("the host is shutting down")),
        first = tokio::time::timeout(HEADER_TIMEOUT, input.next()) => first,
    }
        .map_err(|_| {
            reason::status(
                Code::DeadlineExceeded,
                ErrorReason::DeadlineExceeded,
                "process start timed out",
                &[],
            )
        })?;
    let Some(Ok(wire::RunMachineProcessRequest {
        message: Some(Message::Start(mut start)),
    })) = first
    else {
        return Err(invalid("the first message must start the process"));
    };
    if start.image_default == !start.argv.is_empty() {
        return Err(invalid("exactly one of image_default and argv is required"));
    }
    if start.image_default {
        validate(&wire::ProcessStart {
            argv: vec!["/".to_owned()],
            ..start.clone()
        })?;
    } else {
        validate(&start)?;
    }
    let slot = inner.slot(&start.machine_id, caller)?;
    if start.image_default {
        if slot.image_digest.is_empty() {
            return Err(reason::status(
                Code::FailedPrecondition,
                ErrorReason::UnsupportedForImageMachines,
                "unsupported for system disk machines: the image's default command needs an image machine",
                &[("action", "ran the image's default command")],
            ));
        }
        start.argv = tokio::select! {
            biased;
            () = stopping(&mut shutdown) => return Err(reason::unavailable("the host is shutting down")),
            argv = image_default_argv(&inner, &slot.image_digest, &start, Some(guard.clone())) => argv?,
        };
    }
    let (host, mut live) = tokio::select! {
        biased;
        () = stopping(&mut shutdown) => return Err(reason::unavailable("the host is shutting down")),
        started = begin(&slot, Some(guard.clone())) => started?,
    };
    let (stdin, terminal) = (start.stdin, start.terminal.is_some());
    let (tx, rx) = mpsc::channel(QUEUE);
    // Only an image's root has a workspace context to isolate the process in.
    let guest_statistics = !host.guest_root() && inner.guest_statistics;
    tx.send(guest_start(start, host.guest_root(), guest_statistics))
        .await
        .expect("the receiver is held");
    let opened = tokio::select! {
        biased;
        () = stopping(&mut shutdown) => return Err(reason::unavailable("the host is shutting down")),
        opened = host.run(rx, guest_statistics) => opened,
        // The guest may have started it already: this process is unconfirmed.
        () = stopping(&mut live.stopped) => return Err(reason::aborted("the machine is stopping")),
    };
    let mut events = match opened {
        Ok(events) => events,
        Err(status) => {
            // The guest refused before starting anything, unless it did not answer in time.
            if status.code() != Code::DeadlineExceeded {
                live.confirm();
            }
            return Err(guest_status(&status));
        }
    };
    let (id, early) = tokio::select! {
        biased;
        () = stopping(&mut shutdown) => return Err(reason::unavailable("the host is shutting down")),
        event = first_event(&mut events, &mut live) => event,
    };
    let Some(id) = id.filter(|_| !early) else {
        // Without a start the process's life is uncertain; only a seen id can be confirmed.
        if let Some(id) = id {
            settle(&*host, id, &mut live).await;
        }
        return Err(if early {
            reason::aborted("the machine is stopping")
        } else {
            reason::unavailable("the guest did not start the process")
        });
    };
    let (output, receiver) = mpsc::channel(QUEUE);
    tokio::spawn(async move {
        let input_task = tokio::spawn(forward_input(input, tx, stdin, terminal));
        let (last, ended) = relay(
            &mut events,
            &mut live,
            &output,
            input_task,
            &slot,
            &mut shutdown,
            &guard,
        )
        .await;
        match ended {
            // The guest's own exit event follows the reap.
            Ended::Confirmed => live.confirm(),
            Ended::Unconfirmed => settle(&*host, id, &mut live).await,
        }
        drop(events);
        if let Some(last) = last {
            // A client that stopped reading must not hold the machine up: the machine's own
            // end of the process takes priority over delivering this.
            tokio::select! {
                biased;
                () = stopping(&mut shutdown) => {}
                _ = output.send(last) => {}
                () = stopping(&mut live.stopped) => {}
            }
        }
        drop(live);
    });
    Ok(ReceiverStream::new(receiver))
}

/// What the process's start looked like: its id when the guest announced it, and whether the
/// machine began stopping while it was waited for (then only a late announcement is waited for).
pub(super) async fn first_event(events: &mut Events, live: &mut Live) -> (Option<u64>, bool) {
    use guest::process_event::Event;
    let announced = |event: Result<Option<Result<guest::ProcessEvent, Status>>, _>| match event {
        Ok(Some(Ok(guest::ProcessEvent {
            event: Some(Event::Started(started)),
        }))) => Some(started.id),
        _ => None,
    };
    tokio::select! {
        biased;
        () = stopping(&mut live.stopped) => {
            (announced(tokio::time::timeout(STOP_WAIT, events.next()).await), true)
        }
        event = tokio::time::timeout(HEADER_TIMEOUT, events.next()) => (announced(event), false),
    }
}

/// Asks the guest to end process `id`; the process counts as gone only when it says so.
pub(super) async fn settle(host: &dyn ProcessHost, id: u64, live: &mut Live) {
    if host.stop(id).await {
        live.confirm();
    }
}

/// Whether the guest vouched for the end of the process.
enum Ended {
    /// It reported the exit itself, or its VM is gone.
    Confirmed,
    /// Anything else: the process may still run until the guest says it does not.
    Unconfirmed,
}

/// Relays until the process ends or the stream is cancelled; `Some` is the last message.
async fn relay(
    events: &mut Events,
    live: &mut Live,
    output: &Output,
    mut input_task: tokio::task::JoinHandle<Option<Status>>,
    slot: &Arc<Slot>,
    shutdown: &mut watch::Receiver<bool>,
    guard: &StreamGuard,
) -> (
    Option<Result<wire::RunMachineProcessResponse, Status>>,
    Ended,
) {
    use guest::process_event::Event;
    use wire::run_machine_process_response::Message;
    let mut input_open = true;
    let mut pending = Some(reply(Message::Started(true)));
    let end = loop {
        tokio::select! {
            biased;
            () = stopping(shutdown) => break (None, Ended::Unconfirmed),
            _ = output.closed() => break (None, Ended::Unconfirmed),
            () = stopping(&mut live.stopped) => {
                break (Some(Err(stopped_while_running())), Ended::Unconfirmed);
            }
            failure = &mut input_task, if input_open => {
                input_open = false;
                if let Ok(Some(status)) = failure {
                    break (Some(Err(status)), Ended::Unconfirmed);
                }
            }
            permit = output.reserve(), if pending.is_some() => match permit {
                Ok(permit) => permit.send(Ok(pending.take().expect("checked"))),
                Err(_) => break (None, Ended::Unconfirmed),
            },
            event = events.next(), if pending.is_none() => {
                let message = match event {
                    Some(Ok(guest::ProcessEvent { event: Some(Event::Stdout(data)) })) => Message::Stdout(data),
                    Some(Ok(guest::ProcessEvent { event: Some(Event::Stderr(data)) })) => Message::Stderr(data),
                    Some(Ok(guest::ProcessEvent { event: Some(Event::Exited(exit)) })) => {
                        break match exit.outcome {
                            Some(guest::exited::Outcome::Code(code)) => (Some(Ok(reply(Message::Exit(wire::ProcessExit { outcome: Some(wire::process_exit::Outcome::Code(code)) })))), Ended::Confirmed),
                            Some(guest::exited::Outcome::Signal(signal)) => (Some(Ok(reply(Message::Exit(wire::ProcessExit { outcome: Some(wire::process_exit::Outcome::Signal(signal)) })))), Ended::Confirmed),
                            None => (Some(Err(reason::unavailable("the guest reported no outcome"))), Ended::Unconfirmed),
                        };
                    }
                    // The guest's text may hold process output; it is not passed on.
                    Some(Ok(guest::ProcessEvent { event: Some(Event::OutputFailure(text)) })) => {
                        let message = if text == OUTPUT_NOT_ENDED {
                            "the command exited, but its output did not end within a second and may be incomplete; if it left a process running, redirect the output of that process"
                        } else {
                            "the process's output was lost"
                        };
                        break (Some(Err(reason::unavailable(message))), Ended::Unconfirmed);
                    }
                    Some(Ok(_)) => break (Some(Err(reason::unavailable("the guest sent an unexpected event"))), Ended::Unconfirmed),
                    Some(Err(_)) | None => {
                        let lost = tokio::select! {
                            biased;
                            () = stopping(shutdown) => (reason::unavailable("the host is shutting down"), false),
                            () = stopping(&mut live.stopped) => (stopped_while_running(), false),
                            lost = lost(slot.clone(), Some(guard.clone())) => lost,
                        };
                        // A VM that ended took the process with it.
                        let ended = if lost.1 { Ended::Confirmed } else { Ended::Unconfirmed };
                        break (Some(Err(lost.0)), ended);
                    }
                };
                pending = Some(reply(message));
            }
        }
    };
    if input_open {
        input_task.abort();
        let _ = input_task.await;
    }
    end
}

impl Service {
    pub(crate) async fn run_machine_process_stream<S>(
        &self,
        caller: Caller,
        input: S,
    ) -> Result<ReceiverStream<Result<wire::RunMachineProcessResponse, Status>>, Status>
    where
        S: Stream<Item = Result<wire::RunMachineProcessRequest, Status>> + Unpin + Send + 'static,
    {
        run(self.inner()?, caller, input).await
    }
}
