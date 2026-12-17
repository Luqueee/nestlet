//! The coordinator against real agents (fake runners) and against agents that misbehave.
use nestlet_rig::agent::{AgentConfig, RunnerCommand};
use nestlet_rig::config::{Node, Runner};
use nestlet_rig::coordinator::{NodeLink, Summary, drive};
use nestlet_rig::history::History;
use nestlet_rig::report;
use nestlet_rig::transport::{Channel, local};
use std::collections::HashMap;
use std::io::Cursor;

fn node(name: &str, cpus: u32, runners: &[Runner]) -> Node {
    Node {
        name: name.into(),
        ssh: None,
        cpus,
        memory_mb: 64_000,
        runners: runners.to_vec(),
        env_file: "e".into(),
        workdir: "w".into(),
    }
}

// argv after `sh -c SCRIPT fake`: --host real --id ID --report FILE; a scenario named *fail* fails
const SCRIPT: &str = r#"s=passed; case "$4" in *fail*) s=failed;; esac
printf '{"outcomes":[{"id":"%s","status":"%s","reason":"boom","durationMs":7}]}' "$4" "$s" > "$6""#;

fn live(
    name: &str,
    cpus: u32,
    tag: &str,
) -> (NodeLink, std::thread::JoinHandle<std::io::Result<()>>) {
    let mut commands = HashMap::new();
    commands.insert(
        Runner::Go,
        RunnerCommand {
            program: "sh".into(),
            args: vec!["-c".into(), SCRIPT.into(), "fake".into()],
            cwd: None,
        },
    );
    let config = AgentConfig {
        commands,
        env_file: None,
        host_binary: None,
        fault_host_binary: None,
        sandbox: false,
        scratch: std::env::temp_dir().join(format!("rig-coord.{}.{tag}", std::process::id())),
        binaries: Default::default(),
    };
    let (channel, handle) = local::spawn(config).unwrap();
    (
        NodeLink {
            node: node(name, cpus, &[Runner::Go]),
            channel,
            expected: None,
        },
        handle,
    )
}

/// An agent that says hello (with `protocol`) and then closes.
fn scripted(name: &str, protocol: u32) -> NodeLink {
    let hello =
        format!("{{\"type\":\"hello\",\"protocol\":{protocol},\"rig\":\"x\",\"binaries\":{{}}}}\n");
    NodeLink {
        node: node(name, 4, &[Runner::Go]),
        channel: Channel {
            to_agent: Box::new(std::io::sink()),
            from_agent: Box::new(Cursor::new(hello.into_bytes())),
        },
        expected: None,
    }
}

fn go(names: &[&str]) -> Vec<(Runner, String)> {
    names.iter().map(|n| (Runner::Go, n.to_string())).collect()
}

fn scenarios(summary: &Summary) -> Vec<String> {
    let mut all: Vec<String> = summary.records.iter().map(|r| r.scenario.clone()).collect();
    all.sort();
    all
}

#[test]
fn every_unit_runs_once_and_a_failure_is_reported_with_its_node() {
    let (a, ha) = live("big", 8, "a");
    let (b, hb) = live("small", 4, "b");
    let mut history = History::default();
    let summary = drive(
        vec![a, b],
        go(&["s.1", "s.2", "s.fail", "s.4", "s.5"]),
        20_000,
        &mut history,
    );
    assert_eq!(scenarios(&summary), ["s.1", "s.2", "s.4", "s.5", "s.fail"]);
    assert!(summary.incomplete.is_empty() && summary.refused.is_empty());
    let failed: Vec<_> = summary
        .records
        .iter()
        .filter(|r| r.outcome["status"] == "failed")
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].scenario, "s.fail");
    assert!(!failed[0].retried);
    assert_eq!(history.get("go", "s.1"), Some(7));
    assert_eq!(report::exit_code(&summary), 1);
    assert!(report::table(&summary).contains("FAILED  go s.fail on"));
    ha.join().unwrap().unwrap();
    hb.join().unwrap().unwrap();
}

#[test]
fn a_node_that_disappears_hands_its_units_to_another() {
    let (live_node, handle) = live("live", 4, "lost");
    let dead = scripted("dead", nestlet_rig::protocol::PROTOCOL);
    let summary = drive(
        vec![dead, live_node],
        go(&["s.1", "s.2", "s.3", "s.4"]),
        20_000,
        &mut History::default(),
    );
    assert_eq!(scenarios(&summary), ["s.1", "s.2", "s.3", "s.4"]);
    assert!(summary.records.iter().all(|r| r.node == "live"));
    assert!(summary.records.iter().any(|r| r.retried));
    assert!(summary.incomplete.is_empty());
    assert_eq!(report::exit_code(&summary), 0);
    handle.join().unwrap().unwrap();
}

#[test]
fn a_node_with_another_protocol_is_refused_and_makes_the_run_incomplete() {
    let (live_node, handle) = live("live", 4, "proto");
    let summary = drive(
        vec![scripted("old", 999), live_node],
        go(&["s.1"]),
        20_000,
        &mut History::default(),
    );
    assert_eq!(summary.refused.len(), 1);
    assert_eq!(summary.refused[0].0, "old");
    assert_eq!(scenarios(&summary), ["s.1"]);
    assert_eq!(report::exit_code(&summary), 2);
    assert!(report::table(&summary).contains("node old refused"));
    handle.join().unwrap().unwrap();
}

#[test]
fn work_no_node_can_run_is_not_run_rather_than_hanging() {
    let (live_node, handle) = live("live", 4, "stuck");
    let units = vec![
        (Runner::Ts, "t.1".to_string()),
        (Runner::Go, "s.1".to_string()),
    ];
    let summary = drive(vec![live_node], units, 20_000, &mut History::default());
    assert_eq!(scenarios(&summary), ["s.1"]);
    assert_eq!(summary.incomplete.len(), 1);
    assert_eq!(summary.incomplete[0].1, "t.1");
    assert_eq!(report::exit_code(&summary), 2);
    handle.join().unwrap().unwrap();
}

#[test]
fn reports_are_written_per_sdk_with_node_and_retry() {
    let (a, handle) = live("only", 4, "rep");
    let summary = drive(vec![a], go(&["s.1"]), 20_000, &mut History::default());
    let dir = std::env::temp_dir().join(format!("rig-report.{}", std::process::id()));
    report::write(&summary, &dir).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("go.json")).unwrap()).unwrap();
    assert_eq!(written["sdk"], "go");
    assert_eq!(written["outcomes"][0]["node"], "only");
    assert_eq!(written["outcomes"][0]["retried"], false);
    std::fs::remove_dir_all(dir).unwrap();
    handle.join().unwrap().unwrap();
}

#[test]
fn a_ts_report_is_in_the_runners_format_with_the_earliest_real_start() {
    let record = |scenario: &str, started_at: Option<&str>| nestlet_rig::coordinator::Record {
        sdk: Runner::Ts,
        scenario: scenario.into(),
        node: "n".into(),
        retried: false,
        outcome: serde_json::json!({"id": scenario, "status": "passed"}),
        started_at: started_at.map(str::to_owned),
        log: None,
    };
    let summary = nestlet_rig::coordinator::Summary {
        // "…05Z" is earlier than "…05.1Z" although it sorts after it as text.
        records: vec![
            record("a", Some("2026-01-02T03:04:05Z")),
            record("b", Some("2026-01-02T03:04:05.1Z")),
            record("c", None),
        ],
        ..Default::default()
    };
    let dir = std::env::temp_dir().join(format!("rig-report-ts.{}", std::process::id()));
    report::write(&summary, &dir).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("ts.json")).unwrap()).unwrap();
    assert_eq!(written["sdk"], "typescript");
    assert_eq!(written["startedAt"], "2026-01-02T03:04:05Z");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_node_whose_binaries_differ_or_are_missing_is_refused_by_name() {
    for (reported, wanted) in [(r#"{"nestlet-host":"bb"}"#, "differs"), ("{}", "missing")] {
        let hello = format!(
            "{{\"type\":\"hello\",\"protocol\":{},\"rig\":\"x\",\"binaries\":{reported}}}\n",
            nestlet_rig::protocol::PROTOCOL
        );
        let mut link = scripted("far", nestlet_rig::protocol::PROTOCOL);
        link.channel.from_agent = Box::new(Cursor::new(hello.into_bytes()));
        link.expected = Some([("nestlet-host".to_string(), "aa".to_string())].into());
        let summary = drive(vec![link], go(&["s.1"]), 20_000, &mut History::default());
        assert!(
            summary.refused[0].1.contains("nestlet-host") && summary.refused[0].1.contains(wanted),
            "{:?}",
            summary.refused
        );
        assert_eq!(summary.incomplete.len(), 1);
    }
}
