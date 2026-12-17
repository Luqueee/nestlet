//! What a node runs: reads commands, runs each unit as a runner process (inside the sandbox
//! unless told otherwise), and writes events. It never decides what to run.

use crate::config::Runner;
use crate::protocol::{self, Command, Event, PROTOCOL};
use crate::rundir::RunDir;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How a runner is started; `--host real --id ID --report FILE` is appended.
pub struct RunnerCommand {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
}

pub struct AgentConfig {
    pub commands: HashMap<Runner, RunnerCommand>,
    /// Sourced (by `sh`) before the runner, to set the lab's `NESTLET_*` variables.
    pub env_file: Option<PathBuf>,
    /// The `nestlet-host` to use whatever the environment file says (it exports it for the lab).
    pub host_binary: Option<PathBuf>,
    /// The `nestlet-host` built with `fault-injection`, exported to runners as `NESTLET_FAULT_HOST_BIN`.
    pub fault_host_binary: Option<PathBuf>,
    /// Run each unit through `nestlet-rig sandbox`.
    pub sandbox: bool,
    /// Where each agent makes its own directory for the reports and logs of its units.
    pub scratch: PathBuf,
    /// Digests of the binaries this node runs, announced in `hello`.
    pub binaries: BTreeMap<String, String>,
}

const LOG_TAIL: u64 = 16 * 1024;
const TERM_GRACE: Duration = Duration::from_secs(10);

type Output = Arc<Mutex<dyn Write + Send>>;
type Flags = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

fn send(output: &Output, event: &Event) -> io::Result<()> {
    let mut output = output.lock().expect("output lock");
    output.write_all(protocol::line(event).as_bytes())?;
    output.flush()
}

/// Serves until `Shutdown` or the end of `input`; then cancels what runs and waits for it.
pub fn serve(
    input: impl BufRead,
    output: impl Write + Send + 'static,
    config: &AgentConfig,
) -> io::Result<()> {
    let output: Output = Arc::new(Mutex::new(output));
    send(
        &output,
        &Event::Hello {
            protocol: PROTOCOL,
            rig: env!("CARGO_PKG_VERSION").into(),
            binaries: config.binaries.clone(),
        },
    )?;
    // Private to this agent: another run on this node also numbers its units u1, u2, ... and would
    // otherwise write the same reports and logs. Removed when the agent ends; one that was
    // killed leaves a directory the next agent sweeps.
    let scratch = RunDir::create(&config.scratch, "agent")?;
    let flags: Flags = Flags::default();
    let mut workers = Vec::new();
    let result = (|| {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let command = serde_json::from_str::<Command>(&line).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("bad command {line:?}: {e}"),
                )
            })?;
            match command {
                Command::Run {
                    unit,
                    sdk,
                    scenario,
                    timeout_ms,
                } => {
                    let cancelled = Arc::new(AtomicBool::new(false));
                    if flags
                        .lock()
                        .expect("flags")
                        .insert(unit.clone(), cancelled.clone())
                        .is_some()
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("unit {unit} is already running"),
                        ));
                    }
                    let (output, flags, config_scratch) =
                        (output.clone(), flags.clone(), scratch.path().to_owned());
                    let spec = Spec::new(config, scratch.path(), sdk, &scenario, &unit)?;
                    workers.push(thread::spawn(move || {
                        let _ = work(&output, &unit, &scenario, spec, timeout_ms, &cancelled);
                        flags.lock().expect("flags").remove(&unit);
                        let _ = std::fs::remove_file(config_scratch.join(format!("{unit}.json")));
                        let _ = std::fs::remove_file(config_scratch.join(format!("{unit}.log")));
                    }));
                }
                Command::Cancel { unit } => {
                    if let Some(flag) = flags.lock().expect("flags").get(&unit) {
                        flag.store(true, Ordering::Relaxed);
                    }
                }
                Command::Shutdown => break,
            }
        }
        Ok(())
    })();
    for flag in flags.lock().expect("flags").values() {
        flag.store(true, Ordering::Relaxed);
    }
    for worker in workers {
        let _ = worker.join();
    }
    result
}

/// The process to start for one unit.
struct Spec {
    command: std::process::Command,
    report: PathBuf,
    log: PathBuf,
}

impl Spec {
    fn new(
        config: &AgentConfig,
        scratch: &std::path::Path,
        sdk: Runner,
        scenario: &str,
        unit: &str,
    ) -> io::Result<Self> {
        // The unit becomes part of file names.
        if unit.is_empty()
            || !unit
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            || unit.starts_with('.')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("bad unit id {unit:?}"),
            ));
        }
        let runner = config.commands.get(&sdk).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("this node has no {sdk:?} runner"),
            )
        })?;
        let report = scratch.join(format!("{unit}.json"));
        let log = scratch.join(format!("{unit}.log"));
        let mut argv: Vec<OsString> = Vec::new();
        if config.sandbox {
            argv.extend([
                std::env::current_exe()?.into_os_string(),
                "sandbox".into(),
                "--".into(),
            ]);
        }
        argv.push(runner.program.clone());
        argv.extend(runner.args.iter().cloned());
        argv.extend([
            "--host".into(),
            "real".into(),
            "--id".into(),
            scenario.into(),
            "--report".into(),
            report.clone().into(),
        ]);
        let mut command;
        if let Some(env_file) = &config.env_file {
            command = std::process::Command::new("sh");
            command
                .args(["-c", r#". "$1" && shift && { [ -z "$NESTLET_RIG_HOST_BIN" ] || export NESTLET_HOST_BIN="$NESTLET_RIG_HOST_BIN"; } && exec "$@""#, "sh"])
                .arg(env_file);
            command.args(&argv);
        } else {
            command = std::process::Command::new(&argv[0]);
            command.args(&argv[1..]);
        }
        if let Some(host) = &config.host_binary {
            command.env("NESTLET_RIG_HOST_BIN", host);
        }
        if let Some(fault_host) = &config.fault_host_binary {
            command.env("NESTLET_FAULT_HOST_BIN", fault_host);
        }
        if let Some(cwd) = &runner.cwd {
            command.current_dir(cwd);
        }
        // The runner works inside private directories: it holds them even if this process is killed.
        let used: Vec<&std::path::Path> = [
            Some(scratch),
            runner.cwd.as_deref(),
            Some(runner.program.as_ref()),
        ]
        .into_iter()
        .flatten()
        .collect();
        crate::rundir::keep_alive(&mut command, &used);
        Ok(Self {
            command,
            report,
            log,
        })
    }
}

fn terminate(child: &mut std::process::Child) {
    // SIGTERM lets `nestlet-rig sandbox` take its namespace down and clean up.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let deadline = Instant::now() + TERM_GRACE;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn failed(scenario: &str, reason: String) -> Value {
    json!({"id": scenario, "status": "failed", "reason": reason})
}

fn work(
    output: &Output,
    unit: &str,
    scenario: &str,
    mut spec: Spec,
    timeout_ms: u64,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    send(output, &Event::Started { unit: unit.into() })?;
    let log = std::fs::File::create(&spec.log)?;
    spec.command
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    let started = Instant::now();
    let deadline = started + Duration::from_millis(timeout_ms);
    let (outcome, started_at) = match spec.command.spawn() {
        Err(error) => (
            failed(scenario, format!("cannot start the runner: {error}")),
            None,
        ),
        Ok(mut child) => loop {
            if let Some(status) = child.try_wait()? {
                break read_outcome(&spec.report, scenario, status.to_string());
            }
            if cancelled.load(Ordering::Relaxed) {
                terminate(&mut child);
                break (failed(scenario, "cancelled".into()), None);
            }
            if Instant::now() >= deadline {
                terminate(&mut child);
                break (
                    failed(scenario, format!("timed out after {timeout_ms} ms")),
                    None,
                );
            }
            thread::sleep(Duration::from_millis(50));
        },
    };
    if let Ok(text) = tail(&spec.log) {
        send(
            output,
            &Event::Log {
                unit: unit.into(),
                text,
            },
        )?;
    }
    send(
        output,
        &Event::Result {
            unit: unit.into(),
            outcome,
            started_at,
        },
    )
}

/// The runner's report holds the one scenario it was asked for.
fn read_outcome(
    report: &std::path::Path,
    scenario: &str,
    status: String,
) -> (Value, Option<String>) {
    let parsed = std::fs::read(report)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    match parsed
        .as_ref()
        .and_then(|r| r["outcomes"].as_array())
        .and_then(|o| o.first())
    {
        Some(outcome) => (
            outcome.clone(),
            parsed
                .as_ref()
                .and_then(|r| r["startedAt"].as_str())
                .map(str::to_owned),
        ),
        None => (
            failed(
                scenario,
                format!("the runner ended ({status}) without reporting the scenario"),
            ),
            None,
        ),
    }
}

fn tail(path: &std::path::Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
