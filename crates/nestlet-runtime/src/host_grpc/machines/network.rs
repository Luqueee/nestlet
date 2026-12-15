//! The guest's view of a machine's NIC: configured after the guest control is ready, awaited
//! until the guest confirms it, and observed while the machine runs.

use std::io;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nestlet_protocol::v3::{
    Capability, ConfigureLanRequest, LanObservation, ObserveLanRequest,
    control_client::ControlClient, lan_observation::State,
};
use tonic::{Code, Status};

use super::{reason, wire};
use crate::control::GuestSession;
use reason::ErrorReason;

/// How often the guest is asked while a start waits for its network.
const SETTLE_POLL: Duration = Duration::from_millis(200);
/// How long one request to the guest may take.
pub(super) const ASK: Duration = Duration::from_secs(2);
/// The least a start's last question to the guest may take, however little time is left.
const MIN_ASK: Duration = Duration::from_millis(500);
/// Applying a configuration includes probing a static address for a duplicate.
const CONFIGURE: Duration = Duration::from_secs(15);
/// How often a running machine is observed.
pub(super) const WATCH_POLL: Duration = Duration::from_secs(1);
/// An observation older than this is not reported: the guest is taken to be unreachable.
const FRESH: Duration = Duration::from_secs(5);

/// The guest side of the LAN protocol, replaceable in tests.
pub(in crate::host_grpc) trait Lan: Send + Sync {
    fn configure(
        &self,
        request: ConfigureLanRequest,
        timeout: Duration,
    ) -> io::Result<LanObservation>;
    fn observe(&self, mac: &str, timeout: Duration) -> io::Result<LanObservation>;
}

/// What a machine's network was requested to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Dhcp,
    Static,
    Nat,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Dhcp => "dhcp",
            Mode::Static => "static",
            Mode::Nat => "nat",
        }
    }
}

/// The request sent to the guest at every boot of the machine, with the NIC's MAC.
#[derive(Clone, Debug)]
pub(super) struct Plan {
    pub(super) mode: Mode,
    /// Empty for NAT, whose NIC has no MAC of the host's choosing.
    pub(super) mac: String,
    pub(super) request: ConfigureLanRequest,
}

/// A machine's guest control as the LAN protocol sees it.
pub(super) struct GuestLan(Arc<GuestSession>);

impl GuestLan {
    /// A guest agent too old for the protocol is refused by name: rebuilding its disk is the
    /// only remedy and nothing is substituted.
    pub(super) fn of(session: Arc<GuestSession>) -> io::Result<Arc<dyn Lan>> {
        if !session.supports(Capability::LanNetwork) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the guest agent has no LAN networking; rebuild the system disk with a current agent",
            ));
        }
        Ok(Arc::new(Self(session)))
    }

    /// Runs `call` on the control runtime and waits for it here. Spawning, not blocking on
    /// the runtime, keeps a guest whose control has ended from panicking the caller.
    fn ask<F, Fut>(&self, timeout: Duration, call: F) -> io::Result<LanObservation>
    where
        F: FnOnce(ControlClient<tonic::transport::Channel>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<tonic::Response<LanObservation>, Status>> + Send + 'static,
    {
        let (done, result) = mpsc::channel();
        let client = ControlClient::new(self.0.channel.clone());
        self.0.runtime.spawn(async move {
            let _ = done.send(tokio::time::timeout(timeout, call(client)).await);
        });
        match result.recv_timeout(timeout + Duration::from_secs(1)) {
            Ok(Ok(Ok(response))) => Ok(response.into_inner()),
            Ok(Ok(Err(status))) => Err(io::Error::other(status.message().to_owned())),
            Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the guest did not answer",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "guest control has ended",
            )),
        }
    }
}

impl Lan for GuestLan {
    fn configure(
        &self,
        request: ConfigureLanRequest,
        timeout: Duration,
    ) -> io::Result<LanObservation> {
        self.ask(timeout.min(CONFIGURE), move |mut client| async move {
            client.configure_lan(request).await
        })
    }

    fn observe(&self, mac: &str, timeout: Duration) -> io::Result<LanObservation> {
        let request = ObserveLanRequest {
            mac: mac.to_owned(),
        };
        self.ask(timeout.min(ASK), move |mut client| async move {
            client.observe_lan(request).await
        })
    }
}

/// The message is the guest's own reason, which the SDK reports as the detail.
fn not_configured(detail: impl std::fmt::Display) -> Status {
    reason::status(
        Code::DeadlineExceeded,
        ErrorReason::NetworkTimeout,
        detail.to_string(),
        &[],
    )
}

/// Send `plan` to the guest and wait, within `timeout`, until the guest confirms it. Any
/// other outcome is NETWORK_TIMEOUT with that detail as its message: the guest's own
/// failure (a duplicate address) at once, anything else when the bound expires.
pub(super) fn settle(
    lan: &dyn Lan,
    plan: &Plan,
    timeout: Duration,
) -> Result<LanObservation, Status> {
    let deadline = Instant::now() + timeout;
    let left = || deadline.saturating_duration_since(Instant::now());
    let mut seen = lan
        .configure(plan.request.clone(), left())
        .map_err(not_configured)?;
    // What the guest last said about why it is not done; an unanswered question adds nothing.
    let mut detail = String::new();
    loop {
        match State::try_from(seen.state) {
            Ok(State::Configured) => return Ok(seen),
            Ok(State::Failed) => return Err(not_configured(&seen.detail)),
            _ => {}
        }
        if !seen.detail.is_empty() {
            detail = std::mem::take(&mut seen.detail);
        }
        if left().is_zero() {
            let detail = match detail.as_str() {
                "" => "the guest has not answered",
                detail => detail,
            };
            return Err(not_configured(detail));
        }
        std::thread::sleep(SETTLE_POLL.min(left()));
        seen = match lan.observe(&plan.mac, left().clamp(MIN_ASK, ASK)) {
            Ok(seen) => seen,
            Err(error) => {
                if detail.is_empty() {
                    detail = error.to_string();
                }
                LanObservation {
                    state: State::Configuring as i32,
                    ..LanObservation::default()
                }
            }
        };
    }
}

/// The latest thing known about the guest's NIC.
#[derive(Default)]
pub(super) struct Cell {
    /// Present while the machine runs.
    link: Option<Arc<dyn Lan>>,
    last: Option<Seen>,
    /// Why there is no link, for the status.
    why: String,
}

struct Seen {
    at: Instant,
    unix_ms: i64,
    outcome: Result<LanObservation, String>,
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

impl Cell {
    /// The machine runs and `lan` can ask its guest; `first` is what it just confirmed.
    pub(super) fn attach(&mut self, lan: Arc<dyn Lan>, first: Option<LanObservation>) {
        self.link = Some(lan);
        self.last = None;
        if let Some(first) = first {
            self.record(Ok(first));
        }
    }

    /// The machine does not run (any more): nobody can be asked.
    pub(super) fn detach(&mut self) {
        self.link = None;
        self.last = None;
        self.why = "the machine is not running".to_owned();
    }

    /// The machine runs but its guest cannot report its network.
    pub(super) fn unobservable(&mut self, why: String) {
        self.detach();
        self.why = why;
    }

    pub(super) fn link(&self) -> Option<Arc<dyn Lan>> {
        self.link.clone()
    }

    pub(super) fn record(&mut self, outcome: io::Result<LanObservation>) {
        self.last = Some(Seen {
            at: Instant::now(),
            unix_ms: unix_ms(),
            outcome: outcome.map_err(|error| error.to_string()),
        });
    }

    /// The wire status: the guest's latest answer, or UNKNOWN with an empty address when it
    /// cannot be asked or has not answered lately. Never an old address.
    pub(super) fn status(&self, plan: &Plan) -> wire::NetworkStatus {
        use wire::network_status::State as Wire;
        let mut status = wire::NetworkStatus {
            state: Wire::Unknown as i32,
            mode: plan.mode.name().to_owned(),
            mac: plan.mac.clone(),
            ..wire::NetworkStatus::default()
        };
        if self.link.is_none() {
            status.detail = match self.why.as_str() {
                "" => "the machine is not running".to_owned(),
                why => why.to_owned(),
            };
            return status;
        }
        let Some(seen) = &self.last else {
            status.detail = "the guest has not been observed yet".to_owned();
            return status;
        };
        status.observe_time = Some(super::timestamp(seen.unix_ms));
        match &seen.outcome {
            Err(reason) => status.detail = format!("the guest cannot be asked: {reason}"),
            Ok(_) if seen.at.elapsed() > FRESH => {
                status.detail = "the guest has not answered lately".to_owned();
            }
            Ok(observation) => {
                status.state = match State::try_from(observation.state) {
                    Ok(State::Configured) => Wire::Configured,
                    Ok(State::Lost | State::Failed) => Wire::Lost,
                    _ => Wire::Configuring,
                } as i32;
                status.detail = observation.detail.clone();
                if !observation.mac.is_empty() {
                    status.mac = observation.mac.clone();
                }
                if status.state == Wire::Configured as i32 {
                    status.address = observation.address.clone();
                    status.prefix = observation.prefix;
                    status.gateway = observation.gateway.clone();
                    status.dns = observation.dns.clone();
                }
            }
        }
        status
    }
}
