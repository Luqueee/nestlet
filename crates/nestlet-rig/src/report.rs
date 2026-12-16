//! What the coordinator tells the user: reports in the runners' format, a table, an exit code.

use crate::config::Runner;
use crate::coordinator::{Summary, sdk_name};
use serde_json::{Value, json};
use std::fmt::Write;
use std::io;
use std::path::Path;

/// Counts of `status` among the records of one SDK.
fn count(summary: &Summary, sdk: Runner, status: &str) -> usize {
    summary
        .records
        .iter()
        .filter(|r| r.sdk == sdk && r.outcome["status"] == status)
        .count()
}

fn sdks(summary: &Summary) -> Vec<Runner> {
    let mut found: Vec<Runner> = Vec::new();
    let all = summary
        .records
        .iter()
        .map(|r| r.sdk)
        .chain(summary.incomplete.iter().map(|i| i.0));
    for sdk in all {
        if !found.contains(&sdk) {
            found.push(sdk);
        }
    }
    found.sort_by_key(|s| sdk_name(*s));
    found
}

/// One file per SDK, `<dir>/<sdk>.json`, in the format a runner writes plus `node` and `retried`
/// on each outcome and an `incomplete` list.
pub fn write(summary: &Summary, dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for sdk in sdks(summary) {
        let outcomes: Vec<Value> = summary
            .records
            .iter()
            .filter(|r| r.sdk == sdk)
            .map(|r| {
                let mut outcome = r.outcome.clone();
                outcome["node"] = json!(r.node);
                outcome["retried"] = json!(r.retried);
                outcome
            })
            .collect();
        let incomplete: Vec<Value> = summary
            .incomplete
            .iter()
            .filter(|i| i.0 == sdk)
            .map(|i| json!({"id": i.1, "reason": i.2}))
            .collect();
        let report = json!({"host": "real", "sdk": sdk_name(sdk), "outcomes": outcomes, "incomplete": incomplete});
        std::fs::write(
            dir.join(format!("{}.json", sdk_name(sdk))),
            serde_json::to_vec_pretty(&report)?,
        )?;
    }
    Ok(())
}

pub fn table(summary: &Summary) -> String {
    let mut text = String::new();
    for (name, reason) in &summary.refused {
        let _ = writeln!(text, "node {name} refused: {reason}");
    }
    for record in summary
        .records
        .iter()
        .filter(|r| r.outcome["status"] == "failed")
    {
        let _ = writeln!(
            text,
            "FAILED  {} {} on {}{}: {}",
            sdk_name(record.sdk),
            record.scenario,
            record.node,
            if record.retried { " (retried)" } else { "" },
            record.outcome["reason"]
                .as_str()
                .unwrap_or("no reason given")
        );
    }
    for record in summary
        .records
        .iter()
        .filter(|r| r.outcome["status"] == "failed")
    {
        if let Some(log) = &record.log {
            let lines: Vec<&str> = log.lines().collect();
            let _ = writeln!(
                text,
                "  log of {} {} (last lines):",
                sdk_name(record.sdk),
                record.scenario
            );
            for line in &lines[lines.len().saturating_sub(5)..] {
                let _ = writeln!(text, "    {line}");
            }
        }
    }
    for (sdk, scenario, reason) in &summary.incomplete {
        let _ = writeln!(text, "NOT RUN {} {scenario}: {reason}", sdk_name(*sdk));
    }
    for sdk in sdks(summary) {
        let _ = writeln!(
            text,
            "{}: {} passed, {} failed, {} skipped, {} not run",
            sdk_name(sdk),
            count(summary, sdk, "passed"),
            count(summary, sdk, "failed"),
            count(summary, sdk, "skipped"),
            summary.incomplete.iter().filter(|i| i.0 == sdk).count()
        );
    }
    let mut nodes: Vec<&str> = summary.records.iter().map(|r| r.node.as_str()).collect();
    nodes.sort_unstable();
    nodes.dedup();
    let per_node: Vec<String> = nodes
        .iter()
        .map(|n| {
            format!(
                "{n} {}",
                summary.records.iter().filter(|r| r.node == *n).count()
            )
        })
        .collect();
    let _ = writeln!(
        text,
        "units per node: {}; wall time {:.0} s",
        per_node.join(", "),
        summary.wall.as_secs_f64()
    );
    text
}

/// 0 all passed or skipped; 1 a scenario failed; 2 the run is incomplete (a unit never ran, or a
/// node was refused). Incomplete wins: a green table over a partial run must not read as success.
pub fn exit_code(summary: &Summary) -> u8 {
    if !summary.incomplete.is_empty() || !summary.refused.is_empty() {
        2
    } else if summary
        .records
        .iter()
        .any(|r| r.outcome["status"] == "failed")
    {
        1
    } else {
        0
    }
}
