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

/// The `sdk` a runner writes in its report.
fn report_sdk(sdk: Runner) -> &'static str {
    match sdk {
        Runner::Go => "go",
        Runner::Ts => "typescript",
    }
}

/// Orders runner timestamps (UTC RFC 3339, fraction optional and of any length) by instant.
fn instant_key(text: &str) -> (&str, String) {
    let body = text.trim_end_matches('Z');
    let (secs, fraction) = body.split_once('.').unwrap_or((body, ""));
    (secs, format!("{fraction:0<9}"))
}

/// `time` as `YYYY-MM-DDTHH:MM:SS.mmmZ`, like JavaScript's `toISOString` (days to civil date by
/// Hinnant's algorithm, so no date dependency).
fn iso(time: std::time::SystemTime) -> String {
    let since = time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let (days, secs) = ((since.as_secs() / 86_400) as i64, since.as_secs() % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60,
        since.subsec_millis()
    )
}

/// One file per SDK, `<dir>/<sdk>.json`, in the format a runner writes (`startedAt` is the
/// earliest of its units' real ones, else when the coordinator began) plus `node` and `retried`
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
        let started_at = summary
            .records
            .iter()
            .filter(|r| r.sdk == sdk)
            .filter_map(|r| r.started_at.as_deref())
            .min_by_key(|t| instant_key(t))
            .map(str::to_owned)
            .or_else(|| summary.started_at.map(iso));
        let mut report = json!({"host": "real", "sdk": report_sdk(sdk)});
        if let Some(started_at) = started_at {
            report["startedAt"] = json!(started_at);
        }
        report["outcomes"] = json!(outcomes);
        report["incomplete"] = json!(incomplete);
        std::fs::write(
            dir.join(format!("{}.json", sdk_name(sdk))),
            serde_json::to_vec_pretty(&report)?,
        )?;
    }
    for record in &summary.records {
        if let Some(log) = &record.log {
            let logs = dir.join("logs");
            std::fs::create_dir_all(&logs)?;
            std::fs::write(
                logs.join(format!("{}-{}.log", sdk_name(record.sdk), record.scenario)),
                log,
            )?;
        }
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

#[cfg(test)]
mod tests {
    use super::iso;
    use std::time::{Duration, UNIX_EPOCH};

    fn at(secs: u64, millis: u32) -> String {
        iso(UNIX_EPOCH + Duration::new(secs, millis * 1_000_000))
    }

    #[test]
    fn a_failed_scenario_keeps_its_log_beside_the_report() {
        use crate::config::Runner;
        use crate::coordinator::{Record, Summary};
        let dir = std::env::temp_dir().join(format!("nestlet-rig-report-{}", std::process::id()));
        let record = |scenario: &str, log: Option<&str>| Record {
            sdk: Runner::Ts,
            scenario: scenario.into(),
            node: "local".into(),
            retried: false,
            outcome: serde_json::json!({"id": scenario, "status": "failed"}),
            started_at: None,
            log: log.map(str::to_owned),
        };
        let summary = Summary {
            records: vec![
                record("a.fails", Some("host: internal: boom\n")),
                record("b.quiet", None),
            ],
            ..Summary::default()
        };
        super::write(&summary, &dir).unwrap();
        let kept = std::fs::read_to_string(dir.join("logs/ts-a.fails.log"));
        let quiet = dir.join("logs/ts-b.quiet.log").exists();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(kept.unwrap(), "host: internal: boom\n");
        assert!(!quiet);
    }
    #[test]
    fn dates_are_formatted_like_to_iso_string() {
        assert_eq!(at(0, 0), "1970-01-01T00:00:00.000Z");
        assert_eq!(at(1_704_067_199, 999), "2023-12-31T23:59:59.999Z");
        assert_eq!(at(1_709_210_096, 789), "2024-02-29T12:34:56.789Z");
    }
}
