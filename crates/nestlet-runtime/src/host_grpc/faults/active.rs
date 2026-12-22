use std::{
    cell::RefCell,
    fmt, io,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

use nestlet_vmm::{
    Backend, Capabilities, DiskStore, Firmware, ImageError, MacOsInstance, MachineSpec,
    macos_bundle::Bundle,
};
use serde::Deserialize;
use tokio::sync::mpsc;
use tonic::Status;

use super::Step;
use crate::host_grpc::machines::{Events, ProcessHost};

/// The longest a fault may stall a step or hold back a termination.
const MAX_DELAY_MS: u64 = 600_000;
/// `shutdown_timeout_ms` only lowers the machine shutdown timeout.
const MAX_SHUTDOWN_MS: u64 = 30_000;

/// The `system.faults` section of the host configuration.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(in crate::host_grpc) struct Config {
    shutdown_timeout_ms: Option<u64>,
    qemu_terminate: Option<Terminate>,
    guest_stop: Option<GuestStop>,
    cleanup: Option<Cleanup>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Terminate {
    mode: TerminateMode,
    delay_ms: Option<u64>,
    times: Option<u32>,
    machine_name: Option<String>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum TerminateMode {
    Ignore,
    Delay,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct GuestStop {
    mode: GuestStopMode,
    times: Option<u32>,
    machine_name: Option<String>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum GuestStopMode {
    Unconfirmed,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Cleanup {
    step: CleanupStep,
    mode: CleanupMode,
    delay_ms: Option<u64>,
    times: Option<u32>,
    machine_name: Option<String>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum CleanupStep {
    Processes,
    InstanceStop,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum CleanupMode {
    Fail,
    Delay,
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// A delay is given exactly when the mode stalls, and is bounded.
fn check_delay(point: &str, stalls: bool, delay_ms: Option<u64>) -> io::Result<()> {
    match (stalls, delay_ms) {
        (true, Some(ms)) if (1..=MAX_DELAY_MS).contains(&ms) => Ok(()),
        (true, _) => Err(invalid(format!(
            "faults.{point}: delay_ms must be 1..={MAX_DELAY_MS} in mode delay"
        ))),
        (false, Some(_)) => Err(invalid(format!(
            "faults.{point}: delay_ms only applies to mode delay"
        ))),
        (false, None) => Ok(()),
    }
}

fn check_schedule(point: &str, times: Option<u32>, name: Option<&str>) -> io::Result<()> {
    if times == Some(0) {
        return Err(invalid(format!("faults.{point}: times must be at least 1")));
    }
    if name.is_some_and(|name| name.is_empty() || name.len() > 128) {
        return Err(invalid(format!(
            "faults.{point}: machine_name must be 1 to 128 bytes"
        )));
    }
    Ok(())
}

impl Config {
    fn validate(&self) -> io::Result<()> {
        if self
            .shutdown_timeout_ms
            .is_some_and(|ms| !(100..=MAX_SHUTDOWN_MS).contains(&ms))
        {
            return Err(invalid(format!(
                "faults.shutdown_timeout_ms must be 100..={MAX_SHUTDOWN_MS}"
            )));
        }
        if let Some(fault) = &self.qemu_terminate {
            check_delay(
                "qemu_terminate",
                fault.mode == TerminateMode::Delay,
                fault.delay_ms,
            )?;
            check_schedule("qemu_terminate", fault.times, fault.machine_name.as_deref())?;
        }
        if let Some(fault) = &self.guest_stop {
            check_schedule("guest_stop", fault.times, fault.machine_name.as_deref())?;
        }
        if let Some(fault) = &self.cleanup {
            check_delay("cleanup", fault.mode == CleanupMode::Delay, fault.delay_ms)?;
            check_schedule("cleanup", fault.times, fault.machine_name.as_deref())?;
        }
        Ok(())
    }
}

/// Validates the section a host configuration holds.
pub(in crate::host_grpc) fn check(config: Option<&Config>) -> io::Result<()> {
    config.map_or(Ok(()), Config::validate)
}

static PLAN: OnceLock<Arc<Config>> = OnceLock::new();

/// Makes the faults the host's, and says so on stderr. Done once, before the socket is bound.
pub(in crate::host_grpc) fn install(config: Option<Config>) {
    if let Some(config) = config {
        eprintln!(
            "nestletd: WARNING: fault injection is enabled ({config:?}); this host is for tests only"
        );
        let _ = PLAN.set(Arc::new(config));
    }
}

pub(in crate::host_grpc) fn shutdown_timeout(default: Duration) -> Duration {
    PLAN.get()
        .and_then(|plan| plan.shutdown_timeout_ms)
        .map_or(default, Duration::from_millis)
}

/// Whether a fault with this schedule fires for an occurrence on machine `name`, counting
/// occurrences in `counter`: the machine's own, since each machine has its counters.
fn fires(times: Option<u32>, filter: Option<&str>, name: &str, counter: &AtomicU32) -> bool {
    if filter.is_some_and(|filter| filter != name) {
        return false;
    }
    times.is_none_or(|times| counter.fetch_add(1, Ordering::SeqCst) < times)
}

/// What the faults of the host do to one machine; counts its occurrences per fault point.
pub(in crate::host_grpc) struct Machine {
    plan: Option<Arc<Config>>,
    /// A machine without a name matches no filter.
    name: String,
    terminate: AtomicU32,
    stop: AtomicU32,
    cleanup: AtomicU32,
}

impl Machine {
    pub(in crate::host_grpc) fn new(name: &str) -> Arc<Self> {
        Arc::new(Self::with(PLAN.get().cloned(), name))
    }

    fn with(plan: Option<Arc<Config>>, name: &str) -> Self {
        Self {
            plan,
            name: name.to_owned(),
            terminate: AtomicU32::new(0),
            stop: AtomicU32::new(0),
            cleanup: AtomicU32::new(0),
        }
    }

    /// The termination fault of this occurrence, if one fires.
    fn terminate(&self) -> Option<&Terminate> {
        let fault = self.plan.as_ref()?.qemu_terminate.as_ref()?;
        fires(
            fault.times,
            fault.machine_name.as_deref(),
            &self.name,
            &self.terminate,
        )
        .then_some(fault)
    }

    /// Whether the guest's confirmation of this process stop is withheld.
    fn withhold_stop(&self) -> bool {
        self.plan
            .as_ref()
            .and_then(|plan| plan.guest_stop.as_ref())
            .is_some_and(|fault| {
                fault.mode == GuestStopMode::Unconfirmed
                    && fires(
                        fault.times,
                        fault.machine_name.as_deref(),
                        &self.name,
                        &self.stop,
                    )
            })
    }

    /// Fails before `step` touches anything, or stalls it, as configured. The caller holds the
    /// machine's resources lock, which is the point of a stall.
    pub(in crate::host_grpc) fn cleanup(&self, step: Step) -> io::Result<()> {
        let Some(fault) = self.plan.as_ref().and_then(|plan| plan.cleanup.as_ref()) else {
            return Ok(());
        };
        let target = match step {
            Step::Processes => CleanupStep::Processes,
            Step::InstanceStop => CleanupStep::InstanceStop,
        };
        if fault.step != target
            || !fires(
                fault.times,
                fault.machine_name.as_deref(),
                &self.name,
                &self.cleanup,
            )
        {
            return Ok(());
        }
        match fault.mode {
            CleanupMode::Fail => Err(io::Error::other(format!(
                "injected cleanup failure at {}",
                match target {
                    CleanupStep::Processes => "processes",
                    CleanupStep::InstanceStop => "instance_stop",
                }
            ))),
            CleanupMode::Delay => {
                thread::sleep(Duration::from_millis(fault.delay_ms.unwrap_or_default()));
                Ok(())
            }
        }
    }

    /// The machine's process host, answering every stop as unconfirmed when `guest_stop` applies.
    pub(in crate::host_grpc) fn processes(
        self: &Arc<Self>,
        host: Arc<dyn ProcessHost>,
    ) -> Arc<dyn ProcessHost> {
        if self
            .plan
            .as_ref()
            .is_some_and(|plan| plan.guest_stop.is_some())
        {
            Arc::new(Unconfirmed {
                inner: host,
                faults: self.clone(),
            })
        } else {
            host
        }
    }

    /// Makes `machine` the one whose VM the backends launched on this thread belong to, until the
    /// guard drops.
    pub(in crate::host_grpc) fn scope(self: &Arc<Self>) -> Scope {
        Scope(CURRENT.replace(Some(self.clone())))
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Machine>>> = const { RefCell::new(None) };
}

pub(in crate::host_grpc) struct Scope(Option<Arc<Machine>>);

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

/// Wraps `backend` so that the VMs launched under the current [`Scope`] obey `qemu_terminate`.
pub(in crate::host_grpc) fn backend(backend: Arc<dyn Backend>) -> Arc<dyn Backend> {
    match CURRENT.with_borrow(Clone::clone) {
        Some(faults)
            if faults
                .plan
                .as_ref()
                .is_some_and(|plan| plan.qemu_terminate.is_some()) =>
        {
            Arc::new(FaultBackend {
                inner: backend,
                faults,
            })
        }
        _ => backend,
    }
}

#[derive(Debug)]
struct FaultBackend {
    inner: Arc<dyn Backend>,
    faults: Arc<Machine>,
}

impl fmt::Debug for Machine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Machine").field("name", &self.name).finish()
    }
}

// Every method is forwarded: the defaults of the trait would hide what the real backend can do.
impl Backend for FaultBackend {
    fn process_owner(&self) -> Option<&Arc<nestlet_vmm::ProcessOwner>> {
        self.inner.process_owner()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn capabilities(&self) -> Capabilities<'_> {
        self.inner.capabilities()
    }
    fn disks(&self) -> &dyn DiskStore {
        self.inner.disks()
    }
    fn firmware(&self) -> Option<&Firmware> {
        self.inner.firmware()
    }
    fn verify_system_disk(
        &self,
        disk: &Path,
        root: &Path,
        timeout: Duration,
    ) -> Result<PathBuf, ImageError> {
        self.inner.verify_system_disk(disk, root, timeout)
    }
    fn macos_bundle(&self) -> Option<&Path> {
        self.inner.macos_bundle()
    }
    fn prepare_macos_instance(
        &self,
        bundle: &Bundle,
        directory: &Path,
    ) -> Result<MacOsInstance, ImageError> {
        self.inner.prepare_macos_instance(bundle, directory)
    }
    fn live_disk_capture(&self) -> bool {
        self.inner.live_disk_capture()
    }
    fn memory_checkpoint(&self) -> bool {
        self.inner.memory_checkpoint()
    }
    fn checkpoint_compatibility(&self) -> io::Result<Vec<(String, String)>> {
        self.inner.checkpoint_compatibility()
    }
    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        control_socket: &Path,
        timeout: Duration,
    ) -> io::Result<Box<dyn nestlet_vmm::Machine>> {
        let machine = self.inner.launch(spec, control_socket, timeout)?;
        Ok(Box::new(FaultMachine {
            inner: Arc::new(Mutex::new(machine)),
            faults: self.faults.clone(),
        }))
    }
    fn launch_connected(
        &self,
        spec: &MachineSpec<'_>,
        instance_dir: &Path,
        control: std::os::unix::net::UnixStream,
        timeout: Duration,
    ) -> io::Result<Box<dyn nestlet_vmm::Machine>> {
        let machine = self
            .inner
            .launch_connected(spec, instance_dir, control, timeout)?;
        Ok(Box::new(FaultMachine {
            inner: Arc::new(Mutex::new(machine)),
            faults: self.faults.clone(),
        }))
    }
}

/// A VM whose termination request can be dropped or held back. Shared with the helper thread
/// of a delayed termination.
struct FaultMachine {
    inner: Arc<Mutex<Box<dyn nestlet_vmm::Machine>>>,
    faults: Arc<Machine>,
}

impl fmt::Debug for FaultMachine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FaultMachine").finish_non_exhaustive()
    }
}

impl FaultMachine {
    fn real(&self) -> std::sync::MutexGuard<'_, Box<dyn nestlet_vmm::Machine>> {
        self.inner.lock().unwrap()
    }
}

impl nestlet_vmm::Machine for FaultMachine {
    fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        self.real().exited()
    }
    fn terminate(&mut self) -> io::Result<()> {
        match self.faults.terminate() {
            None => self.real().terminate(),
            Some(Terminate {
                mode: TerminateMode::Ignore,
                ..
            }) => Ok(()),
            Some(Terminate { delay_ms, .. }) => {
                let delay = Duration::from_millis(delay_ms.unwrap_or_default());
                let machine = self.inner.clone();
                thread::spawn(move || {
                    thread::sleep(delay);
                    let _ = machine.lock().unwrap().terminate();
                });
                Ok(())
            }
        }
    }
    fn diagnostics(&self, exited: bool) -> String {
        self.real().diagnostics(exited)
    }
    fn guest_network_failed(&self) -> bool {
        self.real().guest_network_failed()
    }
    fn capture_disk(&mut self, new_top: &Path, timeout: Duration) -> io::Result<()> {
        self.real().capture_disk(new_top, timeout)
    }
    fn pause(&mut self, timeout: Duration) -> io::Result<()> {
        self.real().pause(timeout)
    }
    fn resume(&mut self, timeout: Duration) -> io::Result<()> {
        self.real().resume(timeout)
    }
    fn save_memory(&mut self, file: &Path, timeout: Duration) -> io::Result<()> {
        self.real().save_memory(file, timeout)
    }
    fn load_memory(&mut self, file: &Path, timeout: Duration) -> io::Result<()> {
        self.real().load_memory(file, timeout)
    }
}

/// A process host whose guest never confirms a stop, which is what an agent that does not
/// answer looks like. The guest is not asked, so the process is left to the real agent.
struct Unconfirmed {
    inner: Arc<dyn ProcessHost>,
    faults: Arc<Machine>,
}

#[tonic::async_trait]
impl ProcessHost for Unconfirmed {
    fn guest_root(&self) -> bool {
        self.inner.guest_root()
    }

    async fn run(
        &self,
        input: mpsc::Receiver<nestlet_protocol::v3::RunInput>,
        guest_statistics: bool,
    ) -> Result<Events, Box<Status>> {
        self.inner.run(input, guest_statistics).await
    }

    async fn stop(&self, id: u64) -> bool {
        !self.faults.withhold_stop() && self.inner.stop(id).await
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/host_grpc_faults.rs"]
mod tests;
