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

fn agent_config(node: &Node, repo: &Path, go_binary: &Path) -> AgentConfig {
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
        sandbox: true,
        scratch: Path::new(&node.workdir).join("agent"),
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
    if let Some(remote) = selected.iter().find(|n| n.ssh.is_some()) {
        return Err(format!(
            "node {} is remote: the SSH transport is not implemented yet (select local nodes with --node)",
            remote.name
        ));
    }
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
    let mut links = Vec::new();
    let mut handles = Vec::new();
    for node in selected {
        let go_binary = Path::new(&node.workdir).join("nestlet-conformance-go");
        if sdks.contains(&Runner::Go) && node.runners.contains(&Runner::Go) {
            build(
                "go build",
                std::process::Command::new("go")
                    .args(["build", "-o"])
                    .arg(&go_binary)
                    .arg("./conformance")
                    .current_dir(repo.join("sdks/go")),
            )?;
        }
        let (channel, handle) = transport::local::spawn(agent_config(node, &repo, &go_binary))
            .map_err(|e| e.to_string())?;
        links.push(NodeLink {
            node: node.clone(),
            channel,
        });
        handles.push(handle);
    }
    let units: Vec<(Runner, String)> = sdks
        .iter()
        .flat_map(|sdk| {
            ids.iter()
                .filter(|id| id.contains(&options.only))
                .map(|id| (*sdk, id.clone()))
        })
        .filter(|(sdk, _)| links.iter().any(|l| l.node.runners.contains(sdk)))
        .collect();
    let summary = drive(links, units, options.timeout_s * 1000, &mut history);
    for handle in handles {
        let _ = handle.join();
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
