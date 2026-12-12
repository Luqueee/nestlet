//! Run one explicit command to completion with bounded captured output.

use crate::{
    ExitStatus, LogMode, OutputCallback, Process, ProcessOutcome, Workspace,
    WorkspaceProcessRequest,
};
use std::{
    fmt, io,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Bounds the guest must acknowledge a start within, and a stop within.
const START_ACK: Duration = Duration::from_secs(30);
const STOP_WAIT: Duration = Duration::from_secs(10);

/// Options for [`Workspace::run`]. `Default` gives a 5 minute deadline and a
/// 16 MiB limit per output stream.
#[derive(Clone)]
pub struct RunOptions {
    /// Wall-clock limit from the start acknowledgement to a confirmed outcome.
    pub timeout: Duration,
    /// Maximum captured bytes for each of stdout and stderr.
    pub max_output_bytes: u64,
    /// Override the image working directory.
    pub cwd: Option<String>,
    /// Environment overrides applied after the image defaults. May hold secrets,
    /// which are not included in `Debug` output.
    pub env: Vec<(String, String)>,
    /// Override the image user.
    pub user: Option<String>,
    /// Offer the workspace proxy settings to the command.
    pub use_proxy: bool,
}

impl fmt::Debug for RunOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunOptions")
            .field("timeout", &self.timeout)
            .field("max_output_bytes", &self.max_output_bytes)
            .field("cwd", &self.cwd)
            .field("env", &"[REDACTED]")
            .field("user", &self.user)
            .field("use_proxy", &self.use_proxy)
            .finish()
    }
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(300),
            max_output_bytes: 16 * 1024 * 1024,
            cwd: None,
            env: Vec::new(),
            user: None,
            use_proxy: false,
        }
    }
}

/// A command that exited with all output captured.
#[derive(Debug, PartialEq, Eq)]
pub struct Output {
    /// Confirmed exit code or signal.
    pub status: ExitStatus,
    /// Captured stdout, byte for byte.
    pub stdout: Vec<u8>,
    /// Captured stderr, byte for byte.
    pub stderr: Vec<u8>,
}

/// Why a run did not produce an [`Output`].
#[derive(Debug)]
pub enum RunError {
    /// The command was not started; the start outcome may be uncertain after a timeout.
    Spawn(io::Error),
    /// A stream exceeded `max_output_bytes`; termination was requested.
    OutputLimit,
    /// The deadline passed. `terminated` is true only if the guest confirmed
    /// that the process was reaped; false does not mean it is still running.
    Timeout { terminated: bool },
    /// The agent or a sink reported incomplete output.
    OutputFailure(String),
    /// Observation ended without a confirmed complete outcome.
    Uncertain(String),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "start command: {e}"),
            Self::OutputLimit => write!(f, "command output exceeded the limit"),
            Self::Timeout { terminated } => write!(
                f,
                "command exceeded its deadline (termination {})",
                if *terminated {
                    "confirmed"
                } else {
                    "not confirmed"
                }
            ),
            Self::OutputFailure(m) => write!(f, "incomplete output: {m}"),
            Self::Uncertain(m) => write!(f, "uncertain outcome: {m}"),
        }
    }
}

impl std::error::Error for RunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(e) => Some(e),
            _ => None,
        }
    }
}

impl Workspace {
    /// Run `argv` in the workspace filesystem to completion and capture its output.
    ///
    /// No shell is used and no image command is applied; see
    /// [`crate::PreparedImage::default_argv`]. Image environment, working
    /// directory and user are defaults for `options`. A stream beyond
    /// `max_output_bytes` fails the run and asks the guest to stop the command.
    /// On timeout the command is asked to stop; the error says whether that was
    /// confirmed. A stalled guest can delay the start acknowledgement by up to
    /// 30 seconds, which the deadline does not include.
    pub fn run<S: AsRef<str>>(
        &self,
        argv: impl IntoIterator<Item = S>,
        options: RunOptions,
    ) -> Result<Output, RunError> {
        let argv: Vec<String> = argv.into_iter().map(|s| s.as_ref().to_owned()).collect();
        run_with(
            |logs| {
                self.spawn_workspace(
                    WorkspaceProcessRequest {
                        argv,
                        cwd: options.cwd.clone(),
                        env: options.env.clone(),
                        user: options.user.clone(),
                        use_proxy: options.use_proxy,
                    },
                    logs,
                    START_ACK,
                )
            },
            &options,
        )
    }
}

type Buffer = Arc<Mutex<Vec<u8>>>;

pub(crate) fn run_with(
    start: impl FnOnce(LogMode) -> io::Result<Process>,
    options: &RunOptions,
) -> Result<Output, RunError> {
    let exceeded = Arc::new(AtomicBool::new(false));
    let (stdout, stderr) = (Buffer::default(), Buffer::default());
    let sink = |buffer: &Buffer| -> OutputCallback {
        let (buffer, exceeded, max) = (buffer.clone(), exceeded.clone(), options.max_output_bytes);
        Box::new(move |bytes| {
            let mut buffer = buffer.lock().unwrap_or_else(PoisonError::into_inner);
            if (buffer.len() as u64).saturating_add(bytes.len() as u64) > max {
                exceeded.store(true, Ordering::Release);
                return Err(io::Error::other("output limit exceeded"));
            }
            buffer.extend_from_slice(bytes);
            Ok(())
        })
    };
    let logs = LogMode::Callbacks {
        stdout: sink(&stdout),
        stderr: sink(&stderr),
    };
    let mut process = start(logs).map_err(RunError::Spawn)?;
    let Some(outcome) = process.wait_deadline(options.timeout) else {
        let terminated = process.stop(STOP_WAIT).unwrap_or(false);
        return Err(RunError::Timeout { terminated });
    };
    // A sink that refused bytes means the captured output is incomplete,
    // whatever the guest then reported.
    if exceeded.load(Ordering::Acquire) {
        return Err(RunError::OutputLimit);
    }
    let take = |buffer: &Buffer| {
        std::mem::take(&mut *buffer.lock().unwrap_or_else(PoisonError::into_inner))
    };
    match outcome {
        ProcessOutcome::Exited(status) => Ok(Output {
            status,
            stdout: take(&stdout),
            stderr: take(&stderr),
        }),
        ProcessOutcome::OutputFailure(m) => Err(RunError::OutputFailure(m)),
        ProcessOutcome::Uncertain(m) => Err(RunError::Uncertain(m)),
    }
}
