//! The end of a host: boots and streams are refused and waited for, machines are destroyed or
//! kept, and the next host adopts the kept ones.

use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use prost::Message as _;
use tonic::Status;

use super::addressing::{NAT_GUEST, loopback_port};
use super::wire::{self, MachineState};
use super::{Inner, Resources, Slot};
use crate::host_grpc::reason;
use crate::kept::{Adoptable, KeptMachine};
use crate::{Backend, MachineResources, TcpForward};

/// How long a host that is stopping gives a kept machine's guest to power off.
const KEEP_TIMEOUT: Duration = Duration::from_secs(20);

/// A blocked stream producer must not make host shutdown wait indefinitely.
const STREAM_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a shutdown lets an operation that holds a machine run before it ends the host's
/// processes under it.
const BUSY_GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Gate {
    closing: bool,
    boots: usize,
    pub(super) streams: usize,
}

/// An operation that boots a VM, counted until it ends so that a shutdown waits for it.
pub(super) struct Boot(Arc<Inner>);

impl Drop for Boot {
    fn drop(&mut self) {
        self.0.gate.lock().unwrap().boots -= 1;
    }
}

/// A producer counted until its task and any delegated blocking work have exited.
pub(super) struct StreamGuard(Arc<StreamPermit>);

impl Clone for StreamGuard {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

struct StreamPermit(Arc<Inner>);

impl Drop for StreamPermit {
    fn drop(&mut self) {
        self.0.gate.lock().unwrap().streams -= 1;
    }
}

/// SIGKILL what `backend` spawned. An embedded runtime shares its process with an application,
/// whose own children it must leave alone.
#[cfg(unix)]
pub(super) fn kill_processes(backend: &dyn Backend) -> io::Result<()> {
    if let Some(owner) = backend.process_owner() {
        return owner.kill();
    }
    let mut killed = 0;
    for pid in children() {
        // SAFETY: a plain signal to a child of this process; a reaped pid only yields ESRCH.
        if unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
            killed += 1;
        }
    }
    if killed > 0 {
        eprintln!("nestletd: killed {killed} process(es) of busy machines");
    }
    Ok(())
}

/// End what this host started: in a daemon, all are its machines'.
#[cfg(windows)]
pub(super) fn kill_processes(_: &dyn Backend) -> io::Result<()> {
    let killed = nestlet_vmm::sys::end_children()?;
    if killed > 0 {
        eprintln!("nestletd: killed {killed} process(es) of busy machines");
    }
    Ok(())
}

/// Every child of this process: in a daemon, all are its machines'.
#[cfg(target_os = "linux")]
fn children() -> Vec<i32> {
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        // The fields after the command name, which may itself contain spaces and parentheses.
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let parent = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(1))
            .and_then(|ppid| ppid.parse::<u32>().ok());
        if parent == Some(me) {
            children.push(pid);
        }
    }
    children
}

/// Every child of this process: in a daemon, all are its machines'.
#[cfg(target_os = "macos")]
fn children() -> Vec<i32> {
    // SAFETY: reads this process's own id.
    let me = unsafe { libc::getpid() };
    // SAFETY: without a buffer the call only answers how many ids one should take.
    let room = unsafe { libc::proc_listchildpids(me, std::ptr::null_mut(), 0) };
    let mut children = vec![0_i32; usize::try_from(room).unwrap_or(0)];
    let bytes = libc::c_int::try_from(size_of_val(children.as_slice())).unwrap_or(0);
    // SAFETY: the buffer is `children`, and `bytes` is its size.
    let found = unsafe { libc::proc_listchildpids(me, children.as_mut_ptr().cast(), bytes) };
    children.truncate(usize::try_from(found).unwrap_or(0));
    children
}

impl Inner {
    pub(super) fn enter_stream(self: &Arc<Self>) -> Result<StreamGuard, Status> {
        let mut gate = self.gate.lock().unwrap();
        if gate.closing {
            return Err(reason::unavailable("the host is shutting down"));
        }
        gate.streams += 1;
        Ok(StreamGuard(Arc::new(StreamPermit(self.clone()))))
    }

    /// Take part in a boot, unless the host is shutting down.
    pub(super) fn enter(self: &Arc<Self>) -> Result<Boot, Status> {
        let mut gate = self.gate.lock().unwrap();
        if gate.closing {
            return Err(reason::unavailable("the host is shutting down"));
        }
        gate.boots += 1;
        Ok(Boot(self.clone()))
    }

    pub(super) fn shutdown(&self, abort: &AtomicBool) -> Result<(), String> {
        {
            let mut gate = self.gate.lock().unwrap();
            gate.closing = true;
            self.stream_shutdown.send_replace(true);
        }
        let stream_deadline = Instant::now() + STREAM_SHUTDOWN_TIMEOUT;
        let mut busy_since: Option<Instant> = None;
        let mut forced = false;
        // A machine that should have been kept was destroyed instead.
        let mut unkept = false;
        loop {
            let aborted = abort.load(Ordering::SeqCst);
            let slots: Vec<_> = self
                .registry
                .lock()
                .unwrap()
                .machines
                .values()
                .cloned()
                .collect();
            let (mut pending, mut busy) = (0, 0);
            for slot in slots {
                match slot.resources.try_lock() {
                    Ok(mut owned) => {
                        if matches!(
                            slot.state(),
                            MachineState::Unspecified | MachineState::Destroyed
                        ) {
                            continue;
                        }
                        if self.keep_locked(&slot, &mut owned) {
                            continue;
                        }
                        unkept |= slot.kept.lock().unwrap().is_some();
                        self.destroy_locked(&slot, &mut owned);
                        if slot.state() != MachineState::Destroyed {
                            eprintln!(
                                "nestletd: machine {} is not destroyed ({:?}), retrying",
                                slot.id,
                                slot.state()
                            );
                            pending += 1;
                        }
                    }
                    Err(std::sync::TryLockError::WouldBlock) => busy += 1,
                    Err(std::sync::TryLockError::Poisoned(_)) => pending += 1,
                }
            }
            let (boots, streams) = {
                let gate = self.gate.lock().unwrap();
                (gate.boots, gate.streams)
            };
            if streams > 0 && Instant::now() >= stream_deadline {
                return Err("stream producer cleanup could not be confirmed".into());
            }
            if pending + busy == 0 && boots == 0 && streams == 0 {
                return if forced {
                    Err("processes were killed after the bound or a second signal".into())
                } else if unkept {
                    Err(
                        "a machine that should be kept did not power off in time and was destroyed"
                            .into(),
                    )
                } else {
                    Ok(())
                };
            }
            // Machines that could be locked are done by now. A boot is cut short at once; what
            // else holds a machine (a command) gets a moment. Either is ended by ending its VM,
            // which its own failure path then cleans up.
            let stuck = boots > 0
                || busy > 0 && busy_since.get_or_insert_with(Instant::now).elapsed() >= BUSY_GRACE;
            if busy == 0 {
                busy_since = None;
            }
            if stuck || aborted {
                self.runtime
                    .kill_processes()
                    .map_err(|e| format!("end the processes of busy machines: {e}"))?;
                forced |= aborted;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Hand a registered machine to the next host: power its guest off, release its VM and
    /// leave its disks. `false` when it cannot be kept (the caller destroys it), which includes
    /// a guest that does not power off within [`KEEP_TIMEOUT`].
    fn keep_locked(&self, slot: &Slot, owned: &mut Resources) -> bool {
        if slot.kept.lock().unwrap().is_none() {
            return false;
        }
        let state = slot.state();
        if state == MachineState::Running {
            let Some(instance) = owned.instance.as_mut() else {
                return false;
            };
            let gone = instance.exited();
            if slot.close_processes(gone).is_err() {
                return false;
            }
            if !gone && let Err(error) = instance.shutdown(KEEP_TIMEOUT) {
                eprintln!("nestletd: machine {} did not power off: {error}", slot.id);
                return false;
            }
            slot.release_stopped(owned);
            slot.set(MachineState::Stopped, String::new());
        } else if state != MachineState::Stopped {
            return false;
        }
        let Some(instance) = owned.instance.as_mut() else {
            return false;
        };
        if let Err(error) = instance.keep() {
            eprintln!("nestletd: machine {} cannot be kept: {error}", slot.id);
            return false;
        }
        // The files are the next host's now: dropping the record releases its lock.
        slot.kept.lock().unwrap().take();
        slot.set(MachineState::Destroyed, String::new());
        true
    }

    /// List again the machines an earlier host kept, as stopped machines. One whose files are
    /// damaged is removed; one this host cannot offer (its network is no longer allowed) is
    /// left where it is. Neither stops the host.
    pub(super) fn adopt_kept(self: &Arc<Self>) {
        let Some(store) = &self.kept else { return };
        let found = match store.recover() {
            Ok(found) => found,
            Err(error) => {
                eprintln!("nestletd: cannot read the kept machines: {error}");
                return;
            }
        };
        for machine in found {
            let id = machine.machine.id().to_owned();
            match self.adopt_one(machine) {
                Ok(()) => {}
                Err((reason, damaged, machine)) => {
                    eprintln!("nestletd: machine {id} is not restored: {reason}");
                    if damaged && let Err(error) = machine.remove() {
                        eprintln!("nestletd: machine {id}: {error}");
                    }
                }
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn adopt_one(self: &Arc<Self>, found: Adoptable) -> Result<(), (String, bool, KeptMachine)> {
        let Adoptable {
            machine,
            name,
            request,
            image_reference,
            image_digest,
            owner,
        } = found;
        let request = match wire::CreateMachineRequest::decode(request.as_slice()) {
            Ok(request) => request,
            Err(error) => {
                return Err((
                    format!("its definition is unreadable: {error}"),
                    true,
                    machine,
                ));
            }
        };
        let resources = MachineResources {
            cpus: request.cpus.unwrap_or(1),
            memory_mib: request.memory_mib.unwrap_or(512),
        };
        let mut planned = match self.network(request.network.as_ref(), request.nat.as_ref()) {
            Ok(planned) => planned,
            Err(status) => return Err((status.message().to_owned(), false, machine)),
        };
        planned.lan = None;
        // The loopback port of a forward is chosen again: the old one may be taken.
        let mut endpoint = None;
        if request.guest_tcp_port != 0 {
            let chosen = loopback_port().ok().zip(planned.config.as_mut());
            let Some((port, config)) = chosen else {
                return Err((
                    "no loopback port for its forward".to_owned(),
                    false,
                    machine,
                ));
            };
            config.forwards = vec![TcpForward {
                host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
                guest: SocketAddrV4::new(NAT_GUEST, request.guest_tcp_port as u16),
            }];
            endpoint = Some(wire::TcpEndpoint {
                address: Ipv4Addr::LOCALHOST.to_string(),
                port: port.into(),
                guest_tcp_port: request.guest_tcp_port,
            });
        }
        let instance = match self
            .runtime
            .adopt(machine.dir(), resources, planned.config.clone())
        {
            Ok(instance) => instance,
            Err(error) => {
                let damaged = matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                );
                return Err((error.to_string(), damaged, machine));
            }
        };
        let slot = match Slot::new(
            owner,
            name,
            String::new(),
            (image_digest, image_reference),
            Some(&planned),
            resources,
            false,
            self.grace,
        ) {
            Ok(slot) => slot,
            Err(error) => return Err((error.to_string(), false, machine)),
        };
        // The machine keeps the identity it had.
        let mut slot = slot;
        Arc::get_mut(&mut slot)
            .expect("a new slot is not shared")
            .id = machine.id().to_owned();
        slot.detached.store(true, Ordering::Relaxed);
        *slot.resources.lock().unwrap() = Resources {
            instance: Some(instance),
            ..Resources::default()
        };
        *slot.forward.lock().unwrap() = endpoint;
        *slot.kept.lock().unwrap() = Some(machine);
        slot.set(MachineState::Stopped, String::new());
        Slot::watch(&slot);
        self.registry
            .lock()
            .unwrap()
            .machines
            .insert(slot.id.clone(), slot);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn a_process_finds_the_ones_it_started() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let found = super::children();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found.contains(&(child.id() as i32)), "{found:?}");
    }
}
