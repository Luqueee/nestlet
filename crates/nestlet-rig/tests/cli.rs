//! `nestlet-rig run` as a process, against a throwaway checkout with one scenario. Neither case
//! reaches a runner, a build or a VM.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn sandbox(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rig-cli.{}.{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let scenarios = dir.join("repo/api/conformance/scenarios");
    std::fs::create_dir_all(&scenarios).unwrap();
    std::fs::write(
        scenarios.join("a.json"),
        r#"{"scenarios":[{"id":"x.one","host":["real"]}]}"#,
    )
    .unwrap();
    dir
}

/// A go-only local node.
fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nestlet-rig"))
        .arg("run")
        .args(args)
        .current_dir(dir.join("repo"))
        .env("NESTLET_RIG_STATE", dir.join("state"))
        // Never built: the cases below stop before or without needing a host.
        .env("NESTLET_HOST_BIN", "/bin/true")
        .env("NESTLET_RIG_NODES", "local")
        .env("NESTLET_RIG_NODE_LOCAL_CPUS", "2")
        .env("NESTLET_RIG_NODE_LOCAL_MEMORY_MB", "1536")
        .env("NESTLET_RIG_NODE_LOCAL_RUNNERS", "go")
        .env("NESTLET_RIG_NODE_LOCAL_ENV_FILE", dir.join("env"))
        .env("NESTLET_RIG_NODE_LOCAL_WORKDIR", dir.join("work"))
        .output()
        .unwrap()
}

#[test]
fn an_only_that_matches_nothing_is_an_error_not_an_empty_success() {
    let dir = sandbox("only");
    let out = run(&dir, &["--only", "nothing.like.this"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--only"));
    assert!(!dir.join("state/reports").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_sdk_no_node_can_run_is_incomplete_with_a_ts_report() {
    let dir = sandbox("ts");
    let out = run(&dir, &["--sdk", "ts"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{stdout}");
    assert!(stdout.contains("NOT RUN ts x.one"), "{stdout}");
    // One directory per run, named in the output.
    let runs: Vec<_> = std::fs::read_dir(dir.join("state/reports"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1);
    assert!(stdout.contains(&runs[0].display().to_string()), "{stdout}");
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(runs[0].join("ts.json")).unwrap()).unwrap();
    assert_eq!(report["sdk"], "typescript");
    assert!(report["startedAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(report["outcomes"].as_array().unwrap().len(), 0);
    assert_eq!(report["incomplete"][0]["id"], "x.one");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_preparation_is_recorded_next_to_the_exit_code() {
    let dir = sandbox("prepare");
    let reports = dir.join("reports");
    // The throwaway checkout has no Go module, so the first preparation step cannot succeed.
    let out = run(&dir, &["--report-dir", reports.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    let recorded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(reports.join("prepared-guests.json")).unwrap())
            .unwrap();
    assert_eq!(recorded["failed"]["node"], "coordinator");
    assert_eq!(recorded["failed"]["step"], "build the Go runner");
    let error = recorded["failed"]["error"].as_str().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains(error));
    assert_eq!(recorded["prepared"], serde_json::json!({}));
    std::fs::remove_dir_all(dir).unwrap();
}
