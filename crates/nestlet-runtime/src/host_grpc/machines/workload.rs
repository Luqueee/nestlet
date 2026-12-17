//! What a machine keeps for the workspace use cases: one host-owned primary workload, a
//! renewable lease as the alternative to the owner stream, and machine discovery.
//!
//! The workload is a foreground process the host starts in an image machine's root and then
//! watches on a task of its own, so it outlives the call that started it. Its output is drained
//! and dropped; only how it ended is kept, for the host session. The lease is a deadline the host
//! enforces itself: renewal, expiry and release all go through one lock, so whichever is seen
//! first wins and a renewal never revives a machine.
use std::sync::OnceLock;

use super::process::{self, Live};
use super::*;
use nestlet_protocol::v3 as guest;
use tokio_stream::StreamExt;

#[derive(Clone, Copy)]
enum Phase {
    /// The machine has not reached RUNNING yet.
    Pending,
    Until(Instant),
    /// Expired or released; the machine is reclaimed, again at this time if that failed.
    Ended(Instant),
}

/// The renewable lease of a machine created with `OWNERSHIP_MODE_LEASE`.
pub(super) struct Lease {
    ttl: OnceLock<Duration>,
    phase: Mutex<Phase>,
}

impl Default for Lease {
    fn default() -> Self {
        Self {
            ttl: OnceLock::new(),
            phase: Mutex::new(Phase::Pending),
        }
    }
}

impl Lease {
    pub(super) fn enable(&self, ttl: Duration) {
        let _ = self.ttl.set(ttl);
    }

    pub(super) fn is_set(&self) -> bool {
        self.ttl.get().is_some()
    }

    /// The machine is RUNNING: the TTL starts, once.
    pub(super) fn begin(&self, now: Instant) {
        let Some(ttl) = self.ttl.get() else { return };
        let mut phase = self.phase.lock().unwrap();
        if matches!(*phase, Phase::Pending) {
            *phase = Phase::Until(now + *ttl);
        }
    }

    /// Extends a live lease by its TTL from `now`; an expired or released one stays so.
    pub(super) fn renew(&self, now: Instant) -> Result<(), Status> {
        let Some(ttl) = self.ttl.get() else {
            return Err(reason::failed_precondition("machine is not leased"));
        };
        let mut phase = self.phase.lock().unwrap();
        match *phase {
            Phase::Until(deadline) if now < deadline => {
                *phase = Phase::Until(now + *ttl);
                Ok(())
            }
            Phase::Pending => Err(reason::failed_precondition(
                "the lease has not started: the machine is not running",
            )),
            _ => Err(reason::failed_precondition(
                "the lease expired or was released",
            )),
        }
    }

    /// Whether the machine is to be reclaimed now. A lease that has run out ends here, under the
    /// lock a renewal needs.
    pub(super) fn due(&self, now: Instant) -> bool {
        let mut phase = self.phase.lock().unwrap();
        match *phase {
            Phase::Until(deadline) if deadline <= now => {
                *phase = Phase::Ended(now);
                true
            }
            Phase::Ended(retry) => retry <= now,
            _ => false,
        }
    }

    /// The machine is being released or reclaimed: no renewal can follow. A failed reclaim is
    /// tried again after another TTL.
    pub(super) fn end(&self, now: Instant) {
        if let Some(ttl) = self.ttl.get() {
            *self.phase.lock().unwrap() = Phase::Ended(now + *ttl);
        }
    }

    pub(super) fn remaining_ms(&self, now: Instant) -> Option<u32> {
        match *self.phase.lock().unwrap() {
            Phase::Until(deadline) => Some(
                u32::try_from(deadline.saturating_duration_since(now).as_millis())
                    .unwrap_or(u32::MAX),
            ),
            _ => None,
        }
    }
}

/// What the host keeps of the primary workload of one machine. Never holds environment values
/// or output.
pub(super) struct Record {
    request_id: String,
    fingerprint: String,
    state: wire::WorkloadState,
    exit: Option<wire::ProcessExit>,
    failure: String,
    cleanup_failure: String,
    release_on_exit: bool,
    /// A failed workload that is certainly gone can be replaced by another start.
    replaceable: bool,
}

impl Record {
    pub(super) fn wire(&self) -> wire::WorkloadStatus {
        wire::WorkloadStatus {
            state: self.state as i32,
            exit: self.exit,
            failure: self.failure.clone(),
            cleanup_failure: self.cleanup_failure.clone(),
            release_on_exit: self.release_on_exit,
        }
    }
}

impl Slot {
    /// Reserves the machine's one primary workload. `Ok(true)` is a new reservation, `Ok(false)`
    /// a replay of the request that holds it.
    fn reserve_workload(
        &self,
        request_id: &str,
        fingerprint: &str,
        release_on_exit: bool,
    ) -> Result<bool, Status> {
        let mut record = self.workload.lock().unwrap();
        match &*record {
            Some(held) if held.request_id == request_id => {
                if held.fingerprint == fingerprint {
                    return Ok(false);
                }
                return Err(reason::already_exists(
                    "request_id was used with different input",
                ));
            }
            Some(held) if !(held.state == wire::WorkloadState::Failed && held.replaceable) => {
                return Err(reason::already_exists(
                    "the machine already has a primary workload",
                ));
            }
            _ => {}
        }
        *record = Some(Record {
            request_id: request_id.to_owned(),
            fingerprint: fingerprint.to_owned(),
            state: wire::WorkloadState::Starting,
            exit: None,
            failure: String::new(),
            cleanup_failure: String::new(),
            release_on_exit,
            replaceable: false,
        });
        drop(record);
        self.changes.send_replace(());
        Ok(true)
    }

    /// Changes the record of `request_id`, if it still holds the reservation.
    fn update_workload(&self, request_id: &str, change: impl FnOnce(&mut Record)) {
        if let Some(record) = self
            .workload
            .lock()
            .unwrap()
            .as_mut()
            .filter(|record| record.request_id == request_id)
        {
            change(record);
        }
        self.changes.send_replace(());
    }

    /// Drops a reservation whose workload never reached the guest.
    fn clear_workload(&self, request_id: &str) {
        let mut record = self.workload.lock().unwrap();
        if record
            .as_ref()
            .is_some_and(|record| record.request_id == request_id)
        {
            *record = None;
        }
        drop(record);
        self.changes.send_replace(());
    }

    fn workload_starting(&self) -> bool {
        self.workload
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|record| record.state == wire::WorkloadState::Starting)
    }
}

fn process_start(
    request: &wire::StartMachineWorkloadRequest,
    argv: Vec<String>,
) -> wire::ProcessStart {
    wire::ProcessStart {
        machine_id: request.machine_id.clone(),
        argv,
        env: request.env.clone(),
        cwd: request.cwd.clone(),
        user: request.user.clone(),
        ..Default::default()
    }
}

/// The shape of a start before the machine is looked at. An explicit argv is checked whole; the
/// rest of an image-default request now, and its argv once the image has resolved it.
fn check_shape(request: &wire::StartMachineWorkloadRequest) -> Result<(), Status> {
    if !is_uuid4(&request.request_id) {
        return Err(reason::invalid_argument(
            "request_id must be a UUID version 4",
        ));
    }
    if request.machine_id.is_empty() {
        return Err(reason::invalid_argument("machine_id is required"));
    }
    if request.image_default == !request.argv.is_empty() {
        return Err(reason::invalid_argument(
            "exactly one of image_default and argv is required",
        ));
    }
    let argv = if request.image_default {
        vec!["/".to_owned()]
    } else {
        request.argv.clone()
    };
    process::validate(&process_start(request, argv))
}

/// The canonical `8-4-4-4-12` form of a version 4 UUID, the contract of `request_id`.
fn is_uuid4(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => *byte == b'-',
            14 => *byte == b'4',
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b' | b'A' | b'B'),
            _ => byte.is_ascii_hexdigit(),
        })
}

/// What a replay is compared by, without keeping the environment values.
fn fingerprint(request: &wire::StartMachineWorkloadRequest) -> String {
    let input = wire::StartMachineWorkloadRequest {
        request_id: String::new(),
        ..request.clone()
    };
    Sha256::digest(format!("{input:?}"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// How the guest ended a workload, or what is not known of it.
struct End {
    exit: Option<wire::ProcessExit>,
    failure: String,
    /// The guest vouched that the process is gone.
    confirmed: bool,
}

impl End {
    fn unknown(failure: impl Into<String>) -> Self {
        Self {
            exit: None,
            failure: failure.into(),
            confirmed: false,
        }
    }

    fn exited(outcome: wire::process_exit::Outcome) -> Self {
        Self {
            exit: Some(wire::ProcessExit {
                outcome: Some(outcome),
            }),
            failure: String::new(),
            confirmed: true,
        }
    }
}

/// Starts the primary workload `request` asks for. Run on a task of its own by the caller, so
/// that a caller that goes away leaves it to the host.
pub(super) async fn start(
    inner: Arc<Inner>,
    request: wire::StartMachineWorkloadRequest,
) -> Result<wire::Machine, Status> {
    check_shape(&request)?;
    let slot = inner.slot(&request.machine_id)?;
    let id = request.request_id.clone();
    if !slot.reserve_workload(&id, &fingerprint(&request), request.release_on_exit)? {
        return replay(&slot).await;
    }
    // Before the guest knows of it, nothing is left behind; afterwards the record says it failed.
    let abandon = |status: Status| {
        slot.clear_workload(&id);
        status
    };
    let failed = |status: Status, replaceable: bool| {
        slot.update_workload(&id, |record| {
            record.state = wire::WorkloadState::Failed;
            record.failure = format!("workload start failed ({:?})", status.code());
            record.replaceable = replaceable;
        });
        status
    };
    if slot.image_digest.is_empty() {
        return Err(abandon(reason::status(
            Code::FailedPrecondition,
            ErrorReason::UnsupportedForImageMachines,
            "unsupported for system disk machines: a primary workload needs an image machine",
            &[("action", "started a primary workload")],
        )));
    }
    let argv = if request.image_default {
        let (catalog, digest) = (inner.clone(), slot.image_digest.clone());
        let detail = tokio::task::spawn_blocking(move || catalog.images.inspect(&digest))
            .await
            .map_err(|_| abandon(reason::internal("workload task failed")))?
            .map_err(|error| abandon(status_of(error)))?;
        let argv = serde_json::from_str(&detail.config_json)
            .ok()
            .and_then(|config| crate::host::default_argv(&config))
            .ok_or_else(|| {
                abandon(reason::failed_precondition(
                    "the image has no valid nonempty default command",
                ))
            })?;
        process::validate(&process_start(&request, argv.clone())).map_err(|_| {
            abandon(reason::failed_precondition(
                "the image's default command is not valid",
            ))
        })?;
        argv
    } else {
        request.argv.clone()
    };
    let (host, mut live) = process::begin(&slot).await.map_err(abandon)?;
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    tx.send(guest_start(&request, argv, inner.guest_statistics))
        .await
        .expect("the receiver is held");
    let opened = tokio::select! {
        biased;
        opened = host.run(rx, inner.guest_statistics) => opened,
        // The guest may have started it already: it is unconfirmed.
        () = process::stopping(&mut live.stopped) => {
            return Err(failed(reason::aborted("the machine is stopping"), false));
        }
    };
    let mut events = match opened {
        Ok(events) => events,
        Err(status) => {
            // The guest refused before starting anything, unless it did not answer in time.
            let refused = status.code() != Code::DeadlineExceeded;
            if refused {
                live.confirm();
            }
            return Err(failed(process::guest_status(&status), refused));
        }
    };
    let (started, early) = process::first_event(&mut events, &mut live).await;
    let Some(process) = started.filter(|_| !early) else {
        // Without a start the process's life is uncertain; only a seen id can be confirmed.
        if let Some(process) = started {
            process::settle(&*host, process, &mut live).await;
        }
        let replaceable = live.is_confirmed();
        return Err(failed(
            if early {
                reason::aborted("the machine is stopping")
            } else {
                reason::unavailable("the guest did not start the workload")
            },
            replaceable,
        ));
    };
    slot.update_workload(&id, |record| record.state = wire::WorkloadState::Running);
    let machine = slot.machine();
    tokio::spawn(watch(
        inner,
        slot,
        host,
        live,
        events,
        process,
        id,
        request.release_on_exit,
    ));
    Ok(machine)
}

/// The outcome of a start seen before, once its first run has settled.
async fn replay(slot: &Slot) -> Result<wire::Machine, Status> {
    // Subscribed before looking, so that no change in between is missed.
    let mut changes = slot.changes.subscribe();
    while slot.workload_starting() {
        if changes.changed().await.is_err() {
            break;
        }
    }
    Ok(slot.machine())
}

/// What the guest is asked to run: the image's root with its configuration, plus only what the
/// caller overrode. No input, no terminal.
fn guest_start(
    request: &wire::StartMachineWorkloadRequest,
    argv: Vec<String>,
    guest_statistics: bool,
) -> guest::RunInput {
    guest::RunInput {
        input: Some(guest::run_input::Input::Start(guest::RunStart {
            process: Some(guest::StartRequest {
                root: guest::ProcessRoot::Workspace as i32,
                argv,
                cwd: Some(request.cwd.clone()).filter(|cwd| !cwd.is_empty()),
                env: request
                    .env
                    .iter()
                    .map(|entry| guest::Env {
                        key: entry.key.clone(),
                        value: entry.value.clone(),
                    })
                    .collect(),
                user: Some(request.user.clone()).filter(|user| !user.is_empty()),
                ignore_output: false,
                proxy_env: Vec::new(),
            }),
            stdin: false,
            terminal: None,
            guest_statistics,
        })),
    }
}

/// Owns the workload until it ends: records how, then releases the machine if asked to.
#[allow(clippy::too_many_arguments)]
async fn watch(
    inner: Arc<Inner>,
    slot: Arc<Slot>,
    host: Arc<dyn ProcessHost>,
    mut live: Live,
    mut events: process::Events,
    process: u64,
    request_id: String,
    release: bool,
) {
    let end = relay(&mut events, &mut live, &slot).await;
    if end.confirmed {
        live.confirm();
    } else {
        process::settle(&*host, process, &mut live).await;
    }
    drop(events);
    let gone = live.is_confirmed();
    slot.update_workload(&request_id, |record| match end.exit {
        Some(exit) => {
            record.state = wire::WorkloadState::Exited;
            record.exit = Some(exit);
        }
        None => {
            record.state = wire::WorkloadState::Failed;
            record.failure = end.failure;
            record.replaceable = gone;
        }
    });
    // The machine waits for its processes, so the workload lets go before it is released.
    drop(live);
    if !release {
        return;
    }
    let id = slot.id.clone();
    let released = tokio::task::spawn_blocking(move || inner.destroy(&id)).await;
    let failure = match released {
        Ok(Ok(machine)) if machine.state == MachineState::Destroyed as i32 => return,
        Ok(Ok(machine)) if !machine.cleanup_failure.is_empty() => machine.cleanup_failure,
        Ok(Ok(_)) => "the machine was not released".to_owned(),
        Ok(Err(status)) => format!("machine release failed ({:?})", status.code()),
        Err(_) => "the release task failed".to_owned(),
    };
    slot.update_workload(&request_id, |record| record.cleanup_failure = failure);
}

/// Drains the workload's events, dropping its output, until it exits or the machine stops.
async fn relay(events: &mut process::Events, live: &mut Live, slot: &Arc<Slot>) -> End {
    use guest::process_event::Event;
    loop {
        let event = tokio::select! {
            biased;
            () = process::stopping(&mut live.stopped) => {
                return End::unknown(
                    "the machine stopped, restarted or was destroyed while the workload ran",
                );
            }
            event = events.next() => event,
        };
        match event {
            Some(Ok(guest::ProcessEvent {
                event: Some(Event::Stdout(_) | Event::Stderr(_) | Event::OutputFailure(_)),
            })) => {}
            Some(Ok(guest::ProcessEvent {
                event: Some(Event::Exited(exited)),
            })) => {
                return match exited.outcome {
                    Some(guest::exited::Outcome::Code(code)) => {
                        End::exited(wire::process_exit::Outcome::Code(code))
                    }
                    Some(guest::exited::Outcome::Signal(signal)) => {
                        End::exited(wire::process_exit::Outcome::Signal(signal))
                    }
                    None => End::unknown("the guest reported no outcome"),
                };
            }
            Some(Ok(_)) => return End::unknown("the guest sent an unexpected event"),
            Some(Err(_)) | None => {
                let (status, vm_gone) = tokio::select! {
                    biased;
                    () = process::stopping(&mut live.stopped) => (
                        reason::aborted(
                            "the machine stopped, restarted or was destroyed while the workload ran",
                        ),
                        false,
                    ),
                    lost = process::lost(slot.clone()) => lost,
                };
                return End {
                    exit: None,
                    failure: status.message().to_owned(),
                    confirmed: vm_gone,
                };
            }
        }
    }
}

impl Inner {
    /// Extends the lease of a live leased machine.
    pub(super) fn renew_lease(&self, id: &str) -> Result<wire::Machine, Status> {
        let slot = self.slot(id)?;
        if !slot.lease.is_set() {
            return Err(reason::failed_precondition("machine is not leased"));
        }
        match slot.state() {
            MachineState::Running | MachineState::Stopped => {}
            state => {
                return Err(reason::failed_precondition(format!(
                    "machine is {}",
                    state.as_str_name()
                )));
            }
        }
        slot.lease.renew(Instant::now())?;
        Ok(slot.machine())
    }

    /// One page of the machines the host session knows, by machine ID.
    pub(super) fn list_machines(
        &self,
        request: wire::ListMachinesRequest,
    ) -> Result<wire::ListMachinesResponse, Status> {
        // A machine still booting is not there yet.
        let slots: Vec<Arc<Slot>> = self
            .registry
            .lock()
            .unwrap()
            .machines
            .values()
            .filter(|slot| slot.state() != MachineState::Unspecified)
            .cloned()
            .collect();
        let (page, next_page_token) = crate::host_grpc::paging::page(
            "machines",
            request.page_size,
            &request.page_token,
            slots,
            |slot| slot.id.as_str(),
        )
        .map_err(|status| *status)?;
        Ok(wire::ListMachinesResponse {
            machines: page.iter().map(|slot| slot.machine()).collect(),
            next_page_token,
        })
    }

    /// The layout the host configuration names `id` by.
    pub(super) fn configured_layout(&self, id: &str) -> Result<PathBuf, Status> {
        self.configured
            .get(id)
            .cloned()
            .ok_or_else(|| reason::not_found("unknown configured image"))
    }
}

/// An import that failed, without the paths its error names.
pub(super) fn import_status(error: io::Error) -> Status {
    let code = status_of(error).code();
    reason::status(
        code,
        reason::generic(code),
        "the configured image could not be imported",
        &[],
    )
}
