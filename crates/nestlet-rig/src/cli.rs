//! `nestlet-rig run`: the local nodes of the configuration, driven for real.

use crate::agent::{AgentConfig, RunnerCommand};
use crate::config::{self, Node, Runner};
use crate::coordinator::{NodeLink, drive};
use crate::history::History;
use crate::{report, scenarios, transport};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Options {
    pub sdks: Option<Vec<Runner>>,
    pub only: String,
    pub nodes: Option<Vec<String>>,
    pub report_dir: Option<PathBuf>,
    pub timeout_s: u64,
}

/// The arguments after `run`.
pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        sdks: None,
        only: String::new(),
        nodes: None,
        report_dir: None,
        timeout_s: 300,
    };
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let mut value = || {
            iter.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--sdk" => {
                let mut sdks = Vec::new();
                for item in value()?.split(',') {
                    sdks.push(match item {
                        "go" => Runner::Go,
                        "ts" => Runner::Ts,
                        _ => return Err(format!("--sdk: {item:?} is not go or ts")),
                    });
                }
                options.sdks = Some(sdks);
            }
            "--only" => options.only = value()?,
            "--node" => options.nodes = Some(value()?.split(',').map(str::to_owned).collect()),
            "--report-dir" => options.report_dir = Some(value()?.into()),
            "--timeout-s" => {
                options.timeout_s = value()?
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("--timeout-s needs a positive integer")?;
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(options)
}

fn agent_config(
    node: &Node,
    repo: &Path,
    ts_dir: Option<&Path>,
    go_binary: &Path,
    host: &Path,
    fault_host: Option<&Path>,
) -> AgentConfig {
    let mut commands = HashMap::new();
    commands.insert(
        Runner::Go,
        RunnerCommand {
            program: go_binary.into(),
            args: vec![],
            cwd: Some(repo.join("sdks/go")),
        },
    );
    commands.insert(
        Runner::Ts,
        RunnerCommand {
            program: "node".into(),
            args: vec!["test/conformance/run.mjs".into()],
            cwd: ts_dir.map(Path::to_path_buf),
        },
    );
    commands.retain(|sdk, _| node.runners.contains(sdk));
    AgentConfig {
        commands,
        env_file: Some(node.env_file.clone().into()),
        host_binary: Some(host.to_path_buf()),
        fault_host_binary: fault_host.map(Path::to_path_buf),
        sandbox: true,
        scratch: Path::new(&node.workdir).join("agent"),
        binaries: Default::default(),
    }
}

pub(crate) fn build(what: &str, command: &mut std::process::Command) -> Result<(), String> {
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{what} failed ({status})")),
        Err(error) => Err(format!("{what}: {error}")),
    }
}

/// A node whose CPU or memory budget is below one scenario cannot host a guest.
fn require_a_slot(node: &Node) -> Result<(), String> {
    if node.slots() == 0 {
        return Err(format!(
            "{} has insufficient resources for a guest",
            node.name
        ));
    }
    Ok(())
}

/// Returns the exit code.
pub fn run(options: &Options, nodes: &[Node]) -> Result<u8, String> {
    let repo = std::env::current_dir().map_err(|e| e.to_string())?;
    let scenario_dir = repo.join("api/conformance/scenarios");
    let ids = scenarios::real(&scenario_dir).map_err(|e| {
        format!(
            "{}: {e} (run from a nestlet checkout)",
            scenario_dir.display()
        )
    })?;
    if !ids.iter().any(|id| id.contains(&options.only)) {
        return Err(format!("--only: no scenario matches {:?}", options.only));
    }
    let mut selected: Vec<Node> = match &options.nodes {
        None => nodes.to_vec(),
        Some(names) => {
            let mut chosen = Vec::new();
            for name in names {
                chosen.push(
                    nodes
                        .iter()
                        .find(|n| &n.name == name)
                        .ok_or_else(|| format!("--node: no node named {name}"))?
                        .clone(),
                );
            }
            chosen
        }
    };
    let sdks = options.sdks.clone().unwrap_or_else(|| {
        let mut all: Vec<Runner> = Vec::new();
        for runner in selected.iter().flat_map(|n| n.runners.iter().copied()) {
            if !all.contains(&runner) {
                all.push(runner);
            }
        }
        all
    });
    if !selected
        .iter()
        .any(|node| sdks.iter().any(|sdk| node.runners.contains(sdk)))
    {
        let state =
            config::state_dir(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
        let report_dir = options.report_dir.clone().unwrap_or_else(|| {
            state
                .join("reports")
                .join(format!("run-{}", crate::rundir::unique()))
        });
        let units = sdks
            .iter()
            .flat_map(|sdk| {
                ids.iter()
                    .filter(|id| id.contains(&options.only))
                    .map(|id| (*sdk, id.clone()))
            })
            .collect();
        let summary = drive(
            Vec::new(),
            units,
            options.timeout_s * 1000,
            &mut History::default(),
        );
        report::write(&summary, &report_dir).map_err(|e| format!("writing the reports: {e}"))?;
        print!("{}", report::table(&summary));
        println!("reports in {}", report_dir.display());
        return Ok(report::exit_code(&summary));
    }
    let state = config::state_dir(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
    // Everything this run builds or writes that another run could also write lives here, and goes
    // with it (also on SIGTERM; the next run sweeps what a SIGKILL left).
    crate::rundir::cleanup_on_signals();
    let private =
        crate::rundir::RunDir::create(&state.join("runs"), "run").map_err(|e| e.to_string())?;
    let ts_dir =
        if sdks.contains(&Runner::Ts) && selected.iter().any(|n| n.runners.contains(&Runner::Ts)) {
            Some(crate::ts_runner::build(&repo, &private.path().join("ts"))?)
        } else {
            None
        };
    let history_file = state.join("durations.json");
    let mut history = History::load(&history_file);
    let bin = private.path().join("bin");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let go_binary = bin.join("nestlet-conformance-go");
    let report_dir = options
        .report_dir
        .clone()
        .unwrap_or_else(|| state.join("reports").join(private.name()));
    let mut fixture_ids = std::collections::BTreeMap::new();
    let mut remote_caches = Vec::new();
    // Where the closure below is; named in prepared-guests.json when it fails.
    let mut at = (String::from("coordinator"), "build the Go runner");
    let prepared = (|| -> Result<_, String> {
        // Guest preparation uses the Go machine API even when only TypeScript scenarios are selected.
        build_go(&repo, &go_binary)?;
        at.1 = "snapshot nestlet-host";
        let host = snapshot_host(ensure_host(&repo)?, &bin)?;
        at.1 = "build or snapshot nestlet-host-fault";
        let fault_host = if crate::fault_host::needed(&ids, &options.only) {
            Some(crate::fault_host::snapshot(
                crate::fault_host::ensure(&repo)?,
                &bin,
            )?)
        } else {
            None
        };
        at.1 = "build the guest binaries";
        let binaries = crate::guest_build::build(
            &repo,
            &state.join("guest-build"),
            &private.path().join("guest-bin"),
        )?;
        let conformance = repo.join("api/conformance");
        for node in selected.iter_mut().filter(|n| n.ssh.is_none()) {
            at = (node.name.clone(), "prepare the guests");
            require_a_slot(node)?;
            eprintln!("preparing guests on {}", node.name);
            let (env, id) = crate::guest_cache::prepare(
                Path::new(&node.env_file),
                &binaries,
                &host,
                &go_binary,
                &conformance,
                &state.join("guest-cache"),
                options.timeout_s,
            )?;
            node.env_file = env.to_string_lossy().into_owned();
            fixture_ids.insert(node.name.clone(), id);
        }
        let first_local = selected.iter().find(|n| n.ssh.is_none());
        let local_lab = first_local.map(|n| PathBuf::from(&n.env_file));
        if fault_host.is_some()
            && let Some(env) = &local_lab
        {
            at = (
                "coordinator".into(),
                "check that the default nestlet-host refuses system.faults",
            );
            eprintln!("checking that the default nestlet-host refuses system.faults");
            crate::fault_host::check_default_refuses(&host, &crate::sync::lab_variables(env)?)?;
        }
        let local_identity = first_local.and_then(|n| fixture_ids.get(&n.name)).cloned();
        let expected = if selected.iter().any(|n| n.ssh.is_some()) {
            // Everything a remote node runs is installed from here on every run (rsync sends only what
            // changed), so a rebuilt binary or a new lab disk never needs a manual step.
            let sources = crate::sync::Sources {
                rig: std::env::current_exe().map_err(|e| e.to_string())?,
                host: host.clone(),
                fault_host: fault_host.clone(),
                go_runner: go_binary.clone(),
                scenarios: repo.join("api/conformance"),
            };
            for node in selected.iter_mut().filter(|n| n.ssh.is_some()) {
                require_a_slot(node)?;
                at = (node.name.clone(), "install on the node");
                eprintln!("installing on {}", node.name);
                if let Some(env) = &local_lab {
                    let identity = local_identity
                        .as_deref()
                        .ok_or("prepared local identity is missing")?;
                    let mut guard = crate::remote_cache::Guard::acquire(node, identity)?;
                    node.env_file = format!(
                        "{}/prepared.env",
                        crate::remote_cache::entry(&node.workdir, identity)
                    );
                    crate::sync::run_node(node, &sources, None)?;
                    if !crate::remote_cache::ready(node, identity)? {
                        guard.mode("exclusive")?;
                        if !crate::remote_cache::ready(node, identity)? {
                            crate::remote_cache::begin(node, identity)?;
                            at.1 = "copy the prepared lab";
                            crate::sync::run_prepared(node, &sources, env, identity)?;
                            at.1 = "verify the copied lab";
                            crate::sync::verify_lab(node, env)?;
                            crate::remote_cache::complete(node, identity)?;
                        }
                        guard.mode("shared")?;
                    }
                    at.1 = "verify the copied lab";
                    crate::sync::verify_lab(node, env)?;
                    remote_caches.push((node.clone(), guard));
                    fixture_ids.insert(node.name.clone(), identity.to_owned());
                } else {
                    crate::sync::run_node(node, &sources, None)?;
                    at.1 = "prepare the guests on the node";
                    crate::sync::guest_binaries(node, &binaries)?;
                    let (env, id) =
                        prepare_remote_node(node, &binaries, &host, &go_binary, options.timeout_s)?;
                    node.env_file = env;
                    fixture_ids.insert(node.name.clone(), id);
                }
            }
            at.1 = "compare the installed binaries";
            let digests = local_digests(&host, fault_host.as_deref(), &go_binary)?;
            for node in selected.iter().filter(|n| n.ssh.is_some()) {
                at = (node.name.clone(), "validate the guests");
                validate_remote(node, &digests, options.timeout_s)?;
            }
            Some(digests)
        } else {
            None
        };
        Ok((expected, fault_host, host))
    })();
    let (expected, fault_host, host) = match prepared {
        Ok(done) => done,
        Err(error) => {
            // The reports of a run that never started are still written, so the failure is findable.
            let _ = write_preparation_failure(&report_dir, &at.0, at.1, &error, &fixture_ids);
            return Err(error);
        }
    };
    let mut links = Vec::new();
    let mut handles = Vec::new();
    let mut ssh_children = Vec::new();
    for node in selected {
        if node.ssh.is_some() {
            let (channel, child) =
                transport::ssh::spawn(&node).map_err(|e| format!("ssh to {}: {e}", node.name))?;
            links.push(NodeLink {
                node: node.clone(),
                channel,
                expected: expected.clone(),
            });
            ssh_children.push(child);
        } else {
            let (channel, handle) = transport::local::spawn(agent_config(
                &node,
                &repo,
                ts_dir.as_deref(),
                &go_binary,
                &host,
                fault_host.as_deref(),
            ))
            .map_err(|e| e.to_string())?;
            links.push(NodeLink {
                node: node.clone(),
                channel,
                expected: None,
            });
            handles.push(handle);
        }
    }
    let units: Vec<(Runner, String)> = sdks
        .iter()
        .flat_map(|sdk| {
            ids.iter()
                .filter(|id| id.contains(&options.only))
                .map(|id| (*sdk, id.clone()))
        })
        .collect();
    let summary = drive(links, units, options.timeout_s * 1000, &mut history);
    for handle in handles {
        let _ = handle.join();
    }
    for mut child in ssh_children {
        let _ = child.wait();
    }
    for (node, guard) in remote_caches {
        drop(guard);
        if let Err(error) = crate::sync::prune(&node) {
            eprintln!(
                "nestlet-rig: cannot clean remote cache on {}: {error}",
                node.name
            );
        }
    }
    if let Err(error) = history.save(&history_file) {
        eprintln!("nestlet-rig: cannot save the duration history: {error}");
    }
    // One directory per run (chosen before preparation): two runs never overwrite each other.
    report::write(&summary, &report_dir).map_err(|e| format!("writing the reports: {e}"))?;
    std::fs::write(
        report_dir.join("prepared-guests.json"),
        serde_json::to_vec_pretty(&fixture_ids).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("writing guest identities: {e}"))?;
    print!("{}", report::table(&summary));
    println!("reports in {}", report_dir.display());
    Ok(report::exit_code(&summary))
}

/// Records where guest preparation stopped, next to the identities that were prepared before it.
pub fn write_preparation_failure(
    report_dir: &Path,
    node: &str,
    step: &str,
    error: &str,
    prepared: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    std::fs::create_dir_all(report_dir).map_err(|e| e.to_string())?;
    let report = serde_json::json!({
        "failed": { "node": node, "step": step, "error": error },
        "prepared": prepared,
    });
    std::fs::write(
        report_dir.join("prepared-guests.json"),
        serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

fn validate_remote(
    node: &Node,
    expected: &std::collections::BTreeMap<String, String>,
    timeout_s: u64,
) -> Result<(), String> {
    let mut probe = node.clone();
    probe.runners = vec![Runner::Go];
    let (channel, mut child) =
        transport::ssh::spawn(&probe).map_err(|e| format!("validating {}: {e}", node.name))?;
    let summary = drive(
        vec![NodeLink {
            node: probe,
            channel,
            expected: Some(expected.clone()),
        }],
        vec![(Runner::Go, "processes.boot-runs-no-workload".into())],
        timeout_s * 1000,
        &mut History::default(),
    );
    let _ = child.wait();
    validate_remote_result(&node.name, &summary)
}

fn validate_remote_result(node: &str, summary: &crate::coordinator::Summary) -> Result<(), String> {
    if summary.refused.is_empty()
        && summary.incomplete.is_empty()
        && summary.records.len() == 1
        && summary.records[0].outcome["status"] == "passed"
    {
        return Ok(());
    }
    let reason = summary
        .refused
        .first()
        .map(|(_, reason)| reason.as_str())
        .or_else(|| {
            summary
                .incomplete
                .first()
                .map(|(_, _, reason)| reason.as_str())
        })
        .or_else(|| {
            summary
                .records
                .first()
                .and_then(|r| r.outcome["reason"].as_str())
        })
        .unwrap_or("validation did not pass");
    Err(format!(
        "guest portability validation on {node} failed: {reason}; check the node architecture and that the prepared guest was copied intact"
    ))
}

/// `nestlet-rig agent --workdir W --env-file F --runners go[,ts]`: what a remote node runs.
pub fn agent(args: &[String]) -> Result<(), String> {
    let (mut workdir, mut env_file, mut runners) = (None, None, None);
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--workdir" => workdir = Some(PathBuf::from(value)),
            "--env-file" => env_file = Some(PathBuf::from(value)),
            "--runners" => runners = Some(value.clone()),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    crate::rundir::cleanup_on_signals();
    let (workdir, env_file, runners) = (
        workdir.ok_or("--workdir is required")?,
        env_file.ok_or("--env-file is required")?,
        runners.ok_or("--runners is required")?,
    );
    let mut commands = HashMap::new();
    for runner in runners.split(',') {
        match runner {
            "go" => {
                commands.insert(
                    Runner::Go,
                    RunnerCommand {
                        program: workdir.join("bin/nestlet-conformance-go").into(),
                        args: vec![
                            "--conformance".into(),
                            workdir.join("api/conformance").into(),
                        ],
                        cwd: None,
                    },
                );
            }
            other => {
                return Err(format!(
                    "this agent cannot run {other:?} (only go is installed by sync)"
                ));
            }
        }
    }
    let config = AgentConfig {
        commands,
        env_file: Some(env_file),
        host_binary: None,
        fault_host_binary: Some(workdir.join("bin/nestlet-host-fault")).filter(|p| p.exists()),
        sandbox: true,
        scratch: workdir.join("agent"),
        binaries: crate::digest::directory(&workdir.join("bin")),
    };
    crate::agent::serve(
        std::io::BufReader::new(std::io::stdin()),
        std::io::stdout(),
        &config,
    )
    .map_err(|e| e.to_string())
}

fn prepare_remote_node(
    node: &Node,
    binaries: &crate::guest_build::GuestBinaries,
    host: &Path,
    runner: &Path,
    timeout_s: u64,
) -> Result<(String, String), String> {
    let destination = node.ssh.as_deref().ok_or("remote preparation needs SSH")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let hashes: Vec<String> = [
        exe.as_path(),
        binaries.agent.as_path(),
        binaries.oci_prepare.as_path(),
        binaries.workload.as_path(),
        binaries.fixture_script.as_path(),
        host,
        runner,
    ]
    .into_iter()
    .map(|p| crate::digest::file(p).map_err(|e| format!("{}: {e}", p.display())))
    .collect::<Result<_, _>>()?;
    let q = crate::transport::ssh::quote;
    let script = format!(
        "{} prepare-node {} {} {} {}",
        q(&format!("{}/bin/nestlet-rig", node.workdir)),
        q(&node.env_file),
        q(&node.workdir),
        timeout_s,
        hashes.join(" ")
    );
    let output = std::process::Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "--",
            destination,
            &script,
        ])
        .output()
        .map_err(|e| format!("preparing {}: {e}", node.name))?;
    if !output.status.success() {
        return Err(format!(
            "preparing {}: {}",
            node.name,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("invalid prepared-lab response from {}: {e}", node.name))
}

/// Internal remote preparation. Refuses stale executables before using them.
pub fn prepare_node(args: &[String]) -> Result<(), String> {
    if args.len() != 10 {
        return Err("prepare-node requires ENV WORKDIR TIMEOUT and seven SHA-256 digests".into());
    }
    let timeout_s: u64 = args[2]
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or("invalid preparation timeout")?;
    let workdir = Path::new(&args[1]);
    let bins = crate::guest_build::GuestBinaries {
        agent: workdir.join("bin/nestlet-agent"),
        oci_prepare: workdir.join("bin/nestlet-oci-prepare"),
        workload: workdir.join("bin/nestlet-conformance-workload"),
        fixture_script: workdir.join("bin/nestlet-oci-fixture-build"),
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let host = workdir.join("bin/nestlet-host");
    let runner = workdir.join("bin/nestlet-conformance-go");
    for (path, expected) in [
        &exe,
        &bins.agent,
        &bins.oci_prepare,
        &bins.workload,
        &bins.fixture_script,
        &host,
        &runner,
    ]
    .into_iter()
    .zip(&args[3..])
    {
        if crate::digest::file(path).map_err(|e| format!("{}: {e}", path.display()))? != *expected {
            return Err(format!("{} differs from the coordinator", path.display()));
        }
    }
    let (env, id) = crate::guest_cache::prepare(
        Path::new(&args[0]),
        &bins,
        &host,
        &runner,
        &workdir.join("api/conformance"),
        &workdir.join("guest-cache"),
        timeout_s,
    )?;
    println!(
        "{}",
        serde_json::to_string(&(env, id)).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn build_go(repo: &Path, output: &Path) -> Result<(), String> {
    let mut go = std::process::Command::new("go");
    go.env("GOTOOLCHAIN", "local")
        .env("GOPROXY", "off")
        .env("GOSUMDB", "off")
        // The digest is compared with the node's: no VCS stamp (a dirty tree changes it) and no paths.
        .args(["build", "-buildvcs=false", "-trimpath", "-o"])
        .arg(output)
        .arg("./conformance")
        .current_dir(repo.join("sdks/go"));
    // It writes into the run's private directory: it holds it even if this process is killed.
    crate::rundir::keep_alive(&mut go, &[output]);
    build("go build", &mut go)
}

/// The `nestlet-host` under test: `NESTLET_HOST_BIN` of this process, else a release build made now.
pub fn ensure_host(repo: &Path) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("NESTLET_HOST_BIN") {
        return Ok(PathBuf::from(path));
    }
    // A release build: a debug one verifies the system disk too slowly for a slower CPU.
    build(
        "cargo build --release (nestlet-host)",
        std::process::Command::new("cargo")
            .args([
                "build",
                "--locked",
                "--offline",
                "--release",
                "-p",
                "nestlet-runtime",
                "--bin",
                "nestlet-host",
            ])
            .current_dir(repo),
    )?;
    Ok(repo.join("target/release/nestlet-host"))
}

/// A private copy of a `nestlet-host` this run built, so another run's `cargo build` cannot replace
/// it under this one. One the caller names with `NESTLET_HOST_BIN` is theirs and is used as is.
fn snapshot_host(host: PathBuf, dir: &Path) -> Result<PathBuf, String> {
    if std::env::var_os("NESTLET_HOST_BIN").is_some() {
        return Ok(host);
    }
    let copy = dir.join("nestlet-host");
    std::fs::copy(&host, &copy).map_err(|e| format!("copying {}: {e}", host.display()))?;
    Ok(copy)
}

fn local_digests(
    host: &Path,
    fault_host: Option<&Path>,
    go_binary: &Path,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut digests = std::collections::BTreeMap::new();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    for (name, path) in [
        ("nestlet-rig", exe),
        ("nestlet-host", host.to_path_buf()),
        ("nestlet-conformance-go", go_binary.to_path_buf()),
    ]
    .into_iter()
    .chain(fault_host.map(|path| ("nestlet-host-fault", path.to_path_buf())))
    {
        digests.insert(
            name.to_owned(),
            crate::digest::file(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        );
    }
    Ok(digests)
}

/// `nestlet-rig sync [--node NAMES] [--lab ENV_FILE] [--faults]`: installs the binaries, the scenarios
/// and, with `--lab`, the lab pieces that file points at, on the selected SSH nodes; `--faults` also
/// installs the fault-injection host.
pub fn sync(args: &[String], nodes: &[Node]) -> Result<(), String> {
    let (mut names, mut lab, mut faults) = (None, None, false);
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        if flag == "--faults" {
            faults = true;
            continue;
        }
        let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--node" => names = Some(value.split(',').map(str::to_owned).collect::<Vec<_>>()),
            "--lab" => lab = Some(PathBuf::from(value)),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let repo = std::env::current_dir().map_err(|e| e.to_string())?;
    let state = config::state_dir(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
    crate::rundir::cleanup_on_signals();
    let private =
        crate::rundir::RunDir::create(&state.join("runs"), "run").map_err(|e| e.to_string())?;
    let bin = private.path().join("bin");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let go_binary = bin.join("nestlet-conformance-go");
    build_go(&repo, &go_binary)?;
    let sources = crate::sync::Sources {
        rig: std::env::current_exe().map_err(|e| e.to_string())?,
        host: snapshot_host(ensure_host(&repo)?, &bin)?,
        fault_host: if faults {
            Some(crate::fault_host::snapshot(
                crate::fault_host::ensure(&repo)?,
                &bin,
            )?)
        } else {
            None
        },
        go_runner: go_binary,
        scenarios: repo.join("api/conformance"),
    };
    let remote: Vec<&Node> = nodes
        .iter()
        .filter(|n| n.ssh.is_some() && names.as_ref().is_none_or(|w| w.contains(&n.name)))
        .collect();
    if remote.is_empty() {
        return Err("no SSH node selected".into());
    }
    for node in remote {
        println!("syncing {}", node.name);
        crate::sync::run_node(node, &sources, lab.as_deref())?;
    }
    Ok(())
}

#[cfg(test)]
mod validation_tests {
    use super::*;
    use crate::coordinator::{Record, Summary};

    fn summary(status: &str) -> Summary {
        Summary {
            records: vec![Record {
                sdk: Runner::Go,
                scenario: "processes.boot-runs-no-workload".into(),
                node: "vm".into(),
                retried: false,
                outcome: serde_json::json!({"status": status, "reason": "workload failed"}),
                started_at: None,
                log: None,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_node_below_one_slot_is_refused_by_name() {
        use crate::config::{SLOT_CPUS, SLOT_MEMORY_MB};
        let node = |cpus, memory_mb| Node {
            name: "small".into(),
            ssh: None,
            cpus,
            memory_mb,
            runners: vec![Runner::Go],
            env_file: String::new(),
            workdir: String::new(),
        };
        assert!(require_a_slot(&node(SLOT_CPUS, SLOT_MEMORY_MB)).is_ok());
        for refused in [
            node(SLOT_CPUS - 1, SLOT_MEMORY_MB),
            node(SLOT_CPUS, SLOT_MEMORY_MB - 1),
        ] {
            let error = require_a_slot(&refused).unwrap_err();
            assert!(
                error.contains("small") && error.contains("insufficient"),
                "{error}"
            );
        }
    }

    #[test]
    fn remote_validation_requires_a_pass_not_a_skip_or_failure() {
        assert!(validate_remote_result("vm", &summary("passed")).is_ok());
        for status in ["failed", "skipped"] {
            let error = validate_remote_result("vm", &summary(status)).unwrap_err();
            assert!(error.contains("vm") && error.contains("workload failed"));
        }
        assert!(validate_remote_result("vm", &Summary::default()).is_err());
    }

    #[test]
    fn remote_preparation_refuses_a_mismatched_workload_before_using_the_lab() {
        let dir = std::env::temp_dir().join(format!("rig-fixture-digest-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let names = [
            "nestlet-agent",
            "nestlet-oci-prepare",
            "nestlet-conformance-workload",
            "nestlet-oci-fixture-build",
            "nestlet-host",
            "nestlet-conformance-go",
        ];
        for name in names {
            std::fs::write(dir.join("bin").join(name), name).unwrap();
        }
        let mut args = vec![
            "/missing/lab.env".to_owned(),
            dir.to_string_lossy().into_owned(),
            "1".to_owned(),
            crate::digest::file(&std::env::current_exe().unwrap()).unwrap(),
        ];
        for name in names {
            let hash = crate::digest::file(&dir.join("bin").join(name)).unwrap();
            args.push(if name == "nestlet-conformance-workload" {
                "wrong".to_owned()
            } else {
                hash
            });
        }
        let result = prepare_node(&args).unwrap_err();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(result.contains("nestlet-conformance-workload") && result.contains("differs"));
    }
}
