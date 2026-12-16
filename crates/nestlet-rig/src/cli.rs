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

fn agent_config(node: &Node, repo: &Path, go_binary: &Path, host: &Path) -> AgentConfig {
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
            cwd: Some(repo.join("sdks/typescript")),
        },
    );
    commands.retain(|sdk, _| node.runners.contains(sdk));
    AgentConfig {
        commands,
        env_file: Some(node.env_file.clone().into()),
        host_binary: Some(host.to_path_buf()),
        sandbox: true,
        scratch: Path::new(&node.workdir).join("agent"),
        binaries: Default::default(),
    }
}

fn build(what: &str, command: &mut std::process::Command) -> Result<(), String> {
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{what} failed ({status})")),
        Err(error) => Err(format!("{what}: {error}")),
    }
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
    let selected: Vec<&Node> = match &options.nodes {
        None => nodes.iter().collect(),
        Some(names) => {
            let mut chosen = Vec::new();
            for name in names {
                chosen.push(
                    nodes
                        .iter()
                        .find(|n| &n.name == name)
                        .ok_or_else(|| format!("--node: no node named {name}"))?,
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
    if sdks.contains(&Runner::Ts) && selected.iter().any(|n| n.runners.contains(&Runner::Ts)) {
        build(
            "npm run build",
            std::process::Command::new("npm")
                .args(["run", "build"])
                .current_dir(repo.join("sdks/typescript"))
                .stdout(std::process::Stdio::null()),
        )?;
    }
    let state = config::state_dir(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
    let history_file = state.join("durations.json");
    let mut history = History::load(&history_file);
    let state_bin = state.join("bin");
    let go_binary = state_bin.join("nestlet-conformance-go");
    if sdks.contains(&Runner::Go) && selected.iter().any(|n| n.runners.contains(&Runner::Go)) {
        build_go(&repo, &go_binary)?;
    }
    let host = ensure_host(&repo)?;
    let expected = if selected.iter().any(|n| n.ssh.is_some()) {
        // Everything a remote node runs is installed from here on every run (rsync sends only what
        // changed), so a rebuilt binary or a new lab disk never needs a manual step.
        let sources = crate::sync::Sources {
            rig: std::env::current_exe().map_err(|e| e.to_string())?,
            host: host.clone(),
            go_runner: go_binary.clone(),
            scenarios: repo.join("api/conformance"),
        };
        let lab_env = nodes
            .iter()
            .find(|n| n.ssh.is_none())
            .map(|n| PathBuf::from(&n.env_file));
        for node in selected.iter().filter(|n| n.ssh.is_some()) {
            eprintln!("installing on {}", node.name);
            crate::sync::run_node(node, &sources, lab_env.as_deref())?;
        }
        Some(local_digests(&host, &go_binary)?)
    } else {
        None
    };
    let mut links = Vec::new();
    let mut handles = Vec::new();
    let mut ssh_children = Vec::new();
    for node in selected {
        if node.ssh.is_some() {
            let (channel, child) =
                transport::ssh::spawn(node).map_err(|e| format!("ssh to {}: {e}", node.name))?;
            links.push(NodeLink {
                node: node.clone(),
                channel,
                expected: expected.clone(),
            });
            ssh_children.push(child);
        } else {
            let (channel, handle) =
                transport::local::spawn(agent_config(node, &repo, &go_binary, &host))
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
    if let Err(error) = history.save(&history_file) {
        eprintln!("nestlet-rig: cannot save the duration history: {error}");
    }
    let report_dir = options
        .report_dir
        .clone()
        .unwrap_or_else(|| state.join("reports"));
    report::write(&summary, &report_dir).map_err(|e| format!("writing the reports: {e}"))?;
    print!("{}", report::table(&summary));
    println!("reports in {}", report_dir.display());
    Ok(report::exit_code(&summary))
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

fn build_go(repo: &Path, output: &Path) -> Result<(), String> {
    build(
        "go build",
        std::process::Command::new("go")
            // The digest is compared with the node's: no VCS stamp (a dirty tree changes it) and no paths.
            .args(["build", "-buildvcs=false", "-trimpath", "-o"])
            .arg(output)
            .arg("./conformance")
            .current_dir(repo.join("sdks/go")),
    )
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

fn local_digests(
    host: &Path,
    go_binary: &Path,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut digests = std::collections::BTreeMap::new();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    for (name, path) in [
        ("nestlet-rig", exe),
        ("nestlet-host", host.to_path_buf()),
        ("nestlet-conformance-go", go_binary.to_path_buf()),
    ] {
        digests.insert(
            name.to_owned(),
            crate::digest::file(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        );
    }
    Ok(digests)
}

/// `nestlet-rig sync [--node NAMES] [--lab ENV_FILE]`: installs the binaries, the scenarios and,
/// with `--lab`, the lab pieces that file points at, on the selected SSH nodes.
pub fn sync(args: &[String], nodes: &[Node]) -> Result<(), String> {
    let (mut names, mut lab) = (None, None);
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--node" => names = Some(value.split(',').map(str::to_owned).collect::<Vec<_>>()),
            "--lab" => lab = Some(PathBuf::from(value)),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let repo = std::env::current_dir().map_err(|e| e.to_string())?;
    let state = config::state_dir(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
    let go_binary = state.join("bin/nestlet-conformance-go");
    build_go(&repo, &go_binary)?;
    let sources = crate::sync::Sources {
        rig: std::env::current_exe().map_err(|e| e.to_string())?,
        host: ensure_host(&repo)?,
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
