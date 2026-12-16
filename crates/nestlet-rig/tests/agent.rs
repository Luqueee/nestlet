//! The agent through the in-process transport, with a fake runner (a shell one-liner) so no QEMU
//! and no namespaces are involved.
use nestlet_rig::agent::{AgentConfig, RunnerCommand};
use nestlet_rig::config::Runner;
use nestlet_rig::protocol::{Command, Event, PROTOCOL, line};
use nestlet_rig::transport::{Channel, local};
use std::collections::HashMap;
use std::io::{BufRead, Write};

// argv after `sh -c SCRIPT fake`: --host real --id ID --report FILE
fn config(script: &str, tag: &str) -> AgentConfig {
    let mut commands = HashMap::new();
    commands.insert(
        Runner::Go,
        RunnerCommand {
            program: "sh".into(),
            args: vec!["-c".into(), script.into(), "fake".into()],
            cwd: None,
        },
    );
    AgentConfig {
        commands,
        env_file: None,
        host_binary: None,
        sandbox: false,
        scratch: std::env::temp_dir().join(format!("rig-agent-test.{}.{tag}", std::process::id())),
        binaries: Default::default(),
    }
}

fn next(channel: &mut Channel) -> Event {
    let mut text = String::new();
    channel.from_agent.read_line(&mut text).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{text:?}: {e}"))
}

fn run(channel: &mut Channel, unit: &str, timeout_ms: u64) {
    let command = Command::Run {
        unit: unit.into(),
        sdk: Runner::Go,
        scenario: "s.one".into(),
        timeout_ms,
    };
    channel
        .to_agent
        .write_all(line(&command).as_bytes())
        .unwrap();
}

fn finish(
    mut channel: Channel,
    handle: std::thread::JoinHandle<std::io::Result<()>>,
    scratch: &std::path::Path,
) {
    channel
        .to_agent
        .write_all(line(&Command::Shutdown).as_bytes())
        .unwrap();
    handle.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(scratch);
}

#[test]
fn a_unit_reports_the_runners_outcome_after_hello_started_and_log() {
    let cfg = config(
        r#"echo running; printf '{"startedAt":"2026-01-02T03:04:05Z","outcomes":[{"id":"%s","status":"passed"}]}' "$4" > "$6""#,
        "ok",
    );
    let scratch = cfg.scratch.clone();
    let (mut channel, handle) = local::spawn(cfg).unwrap();
    assert_eq!(
        next(&mut channel),
        Event::Hello {
            protocol: PROTOCOL,
            rig: env!("CARGO_PKG_VERSION").into(),
            binaries: Default::default()
        }
    );
    run(&mut channel, "u1", 10_000);
    assert_eq!(next(&mut channel), Event::Started { unit: "u1".into() });
    match next(&mut channel) {
        Event::Log { unit, text } => assert!(unit == "u1" && text.contains("running")),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        next(&mut channel),
        Event::Result {
            unit: "u1".into(),
            outcome: serde_json::json!({"id": "s.one", "status": "passed"}),
            started_at: Some("2026-01-02T03:04:05Z".into())
        }
    );
    finish(channel, handle, &scratch);
}

#[test]
fn a_runner_that_dies_without_a_report_is_a_failed_scenario() {
    let cfg = config("exit 3", "nr");
    let scratch = cfg.scratch.clone();
    let (mut channel, handle) = local::spawn(cfg).unwrap();
    next(&mut channel);
    run(&mut channel, "u1", 10_000);
    next(&mut channel);
    next(&mut channel);
    match next(&mut channel) {
        Event::Result { outcome, .. } => {
            assert_eq!(outcome["status"], "failed");
            assert!(
                outcome["reason"]
                    .as_str()
                    .unwrap()
                    .contains("without reporting")
            );
        }
        other => panic!("{other:?}"),
    }
    finish(channel, handle, &scratch);
}

#[test]
fn a_timeout_and_a_cancel_stop_the_runner() {
    let cfg = config("sleep 60", "stop");
    let scratch = cfg.scratch.clone();
    let (mut channel, handle) = local::spawn(cfg).unwrap();
    next(&mut channel);
    run(&mut channel, "slow", 300);
    run(&mut channel, "cancelled", 60_000);
    let mut reasons = HashMap::new();
    let mut cancel_sent = false;
    while reasons.len() < 2 {
        match next(&mut channel) {
            Event::Started { unit } if unit == "cancelled" && !cancel_sent => {
                channel
                    .to_agent
                    .write_all(line(&Command::Cancel { unit }).as_bytes())
                    .unwrap();
                cancel_sent = true;
            }
            Event::Result { unit, outcome, .. } => {
                reasons.insert(unit, outcome["reason"].as_str().unwrap().to_owned());
            }
            _ => {}
        }
    }
    assert!(reasons["slow"].starts_with("timed out"), "{reasons:?}");
    assert_eq!(reasons["cancelled"], "cancelled");
    finish(channel, handle, &scratch);
}

#[test]
fn units_run_at_the_same_time() {
    let cfg = config(
        r#"sleep 1; printf '{"outcomes":[{"id":"%s","status":"passed"}]}' "$4" > "$6""#,
        "par",
    );
    let scratch = cfg.scratch.clone();
    let (mut channel, handle) = local::spawn(cfg).unwrap();
    next(&mut channel);
    let start = std::time::Instant::now();
    for unit in ["a", "b", "c"] {
        run(&mut channel, unit, 10_000);
    }
    let mut results = 0;
    while results < 3 {
        if matches!(next(&mut channel), Event::Result { .. }) {
            results += 1;
        }
    }
    assert!(start.elapsed().as_millis() < 2_500, "{:?}", start.elapsed());
    finish(channel, handle, &scratch);
}

#[test]
fn a_command_the_agent_does_not_know_ends_it_with_an_error() {
    let cfg = config("true", "bad");
    let scratch = cfg.scratch.clone();
    let (mut channel, handle) = local::spawn(cfg).unwrap();
    next(&mut channel);
    channel
        .to_agent
        .write_all(b"{\"type\":\"reboot\"}\n")
        .unwrap();
    assert!(handle.join().unwrap().is_err());
    let _ = std::fs::remove_dir_all(scratch);
}

#[test]
fn the_host_binary_given_to_the_agent_wins_over_the_environment_file() {
    let mut cfg = config(
        r#"printf '{"outcomes":[{"id":"%s","status":"passed","host":"%s"}]}' "$4" "$NESTLET_HOST_BIN" > "$6""#,
        "host",
    );
    let scratch = cfg.scratch.clone();
    std::fs::create_dir_all(&scratch).unwrap();
    let env_file = scratch.join("lab.env");
    std::fs::write(&env_file, "export NESTLET_HOST_BIN=/stale/host\n").unwrap();
    cfg.env_file = Some(env_file);
    cfg.host_binary = Some("/fresh/host".into());
    let (mut channel, handle) = local::spawn(cfg).unwrap();
    next(&mut channel);
    run(&mut channel, "u1", 10_000);
    next(&mut channel);
    next(&mut channel);
    match next(&mut channel) {
        Event::Result { outcome, .. } => assert_eq!(outcome["host"], "/fresh/host"),
        other => panic!("{other:?}"),
    }
    finish(channel, handle, &scratch);
}
