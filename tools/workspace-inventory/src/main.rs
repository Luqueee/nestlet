use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

const CONTEXT: &str =
    "cargo metadata --format-version 1 --locked; default features; no target filter";
const DENIED: &str = "ARCH-DENIED-EDGE";

type Edge = (String, String, String, Option<String>);

struct StrictValue(Value);
impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrictVisitor;
        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictValue;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON value without duplicate keys")
            }
            fn visit_bool<E: Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Bool(v)))
            }
            fn visit_i64<E: Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_u64<E: Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_f64<E: Error>(self, v: f64) -> Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| StrictValue(Value::Number(n)))
                    .ok_or_else(|| E::custom("invalid number"))
            }
            fn visit_str<E: Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_string<E: Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(StrictValue(v)) = seq.next_element()? {
                    values.push(v);
                }
                Ok(StrictValue(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, StrictValue(value))) =
                    map.next_entry::<String, StrictValue>()?
                {
                    if values.insert(key.clone(), value).is_some() {
                        return Err(A::Error::custom(format!("duplicate key {key}")));
                    }
                }
                Ok(StrictValue(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(StrictVisitor)
    }
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && *s == s.trim() && !s.contains('*'))
        .ok_or_else(|| format!("missing or invalid {key}"))
}
fn array<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    v.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing or invalid {key}"))
}
fn fields(v: &Value, expected: &[&str]) -> Result<(), String> {
    let obj = v.as_object().ok_or("expected an object")?;
    if obj.len() != expected.len() || expected.iter().any(|k| !obj.contains_key(*k)) {
        return Err(format!("expected fields {}", expected.join(", ")));
    }
    Ok(())
}
fn edge(v: &Value) -> Result<Edge, String> {
    let kind = text(v, "kind")?;
    if !["normal", "dev", "build"].contains(&kind) {
        return Err(format!("invalid dependency kind {kind}"));
    }
    let target = match v.get("target") {
        Some(Value::Null) => None,
        Some(Value::String(_)) => Some(text(v, "target")?.to_owned()),
        _ => return Err("missing or invalid target".into()),
    };
    Ok((
        text(v, "from")?.into(),
        text(v, "to")?.into(),
        kind.into(),
        target,
    ))
}
fn date(s: &str) -> Option<(u32, u32, u32)> {
    if s.len() != 10
        || s.as_bytes()[4] != b'-'
        || s.as_bytes()[7] != b'-'
        || !s
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return None;
    }
    let y: u32 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400)) => 29,
        2 => 28,
        _ => return None,
    };
    if y == 0 || d == 0 || d > days {
        None
    } else {
        Some((y, m, d))
    }
}
fn expiry_day(s: &str) -> Option<i64> {
    let (year, month, day) = date(s)?;
    let years = i64::from(year - 1);
    let mut days = years * 365 + years / 4 - years / 100 + years / 400;
    for m in 1..month {
        days += i64::from(match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31_u32,
            4 | 6 | 9 | 11 => 30,
            2 if year.is_multiple_of(4)
                && (!year.is_multiple_of(100) || year.is_multiple_of(400)) =>
            {
                29
            }
            2 => 28,
            _ => unreachable!(),
        });
    }
    Some(days + i64::from(day) - 1 - 719_162)
}
fn finding(
    rule: &str,
    severity: &str,
    subject: Value,
    message: String,
    remediation: &str,
) -> Value {
    json!({"rule":rule,"severity":severity,"subject":subject,"message":message,"remediation":remediation,"context":CONTEXT})
}
fn edge_subject(e: &Edge) -> Value {
    json!({"from":e.0,"to":e.1,"kind":e.2,"target":e.3})
}
fn analyze(manifest: &Path, policy_path: &Path) -> Result<Vec<Value>, String> {
    let source = fs::read_to_string(policy_path)
        .map_err(|e| format!("cannot read policy {}: {e}", policy_path.display()))?;
    let StrictValue(policy) =
        serde_json::from_str(&source).map_err(|e| format!("invalid policy JSON: {e}"))?;
    fields(&policy, &["version", "packages", "allow", "exceptions"])?;
    if policy["version"].as_u64() != Some(1) {
        return Err("unsupported policy version".into());
    }
    let mut registered = BTreeSet::new();
    for p in array(&policy, "packages")? {
        fields(p, &["name", "classification", "owner"])?;
        let name = text(p, "name")?;
        text(p, "classification")?;
        text(p, "owner")?;
        if !registered.insert(name.to_string()) {
            return Err(format!("duplicate package {name}"));
        }
    }
    if registered.is_empty() {
        return Err("policy has no packages".into());
    }
    let mut allow = BTreeSet::new();
    for p in array(&policy, "allow")? {
        fields(p, &["from", "to", "kind", "target"])?;
        let e = edge(p)?;
        if !registered.contains(&e.0) || !registered.contains(&e.1) {
            return Err(format!("unknown package in allow {e:?}"));
        }
        if !allow.insert(e.clone()) {
            return Err(format!("duplicate allow {e:?}"));
        }
    }
    let mut exceptions = BTreeMap::new();
    for p in array(&policy, "exceptions")? {
        fields(
            p,
            &[
                "rule", "from", "to", "kind", "target", "owner", "reason", "expires",
            ],
        )?;
        if text(p, "rule")? != DENIED {
            return Err("exception has unknown rule".into());
        }
        let e = edge(p)?;
        text(p, "owner")?;
        text(p, "reason")?;
        if !registered.contains(&e.0) || !registered.contains(&e.1) {
            return Err(format!("unknown package in exception {e:?}"));
        }
        if allow.contains(&e) {
            return Err(format!("exception conflicts with allow {e:?}"));
        }
        let expires = text(p, "expires")?;
        if date(expires).is_none() {
            return Err(format!("invalid exception expiry {expires}"));
        }
        if exceptions.insert(e.clone(), expires.to_string()).is_some() {
            return Err(format!("duplicate exception {e:?}"));
        }
    }
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--manifest-path",
        ])
        .arg(manifest)
        .output()
        .map_err(|e| format!("cannot execute cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let meta: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("invalid cargo metadata: {e}"))?;
    let mut packages = BTreeMap::new();
    for p in array(&meta, "packages")? {
        let id = text(p, "id")?;
        let name = text(p, "name")?;
        if packages.insert(id.to_string(), name.to_string()).is_some() {
            return Err(format!("duplicate package identity {id}"));
        }
    }
    let mut ids = BTreeMap::new();
    let mut actual = BTreeSet::new();
    for m in array(&meta, "workspace_members")? {
        let id = m.as_str().ok_or("invalid workspace member identity")?;
        let name = packages
            .get(id)
            .ok_or("workspace member missing from packages")?;
        if !actual.insert(name.clone()) || ids.insert(id.to_string(), name.clone()).is_some() {
            return Err(format!("ambiguous workspace package {name}"));
        }
    }
    if ids.is_empty() {
        return Err("metadata reports empty workspace".into());
    }
    let mut findings = Vec::new();
    for name in actual.difference(&registered) {
        findings.push(finding(
            "ARCH-UNREGISTERED",
            "error",
            json!({"package":name}),
            format!("Unregistered workspace package {name}"),
            "Register the package with owner and classification.",
        ));
    }
    for name in registered.difference(&actual) {
        findings.push(finding(
            "ARCH-STALE-PACKAGE",
            "error",
            json!({"package":name}),
            format!("Stale registration {name}"),
            "Remove the registration or restore the workspace member.",
        ));
    }
    let nodes = array(
        meta.get("resolve").ok_or("metadata lacks resolve")?,
        "nodes",
    )?;
    let mut seen = BTreeSet::new();
    let mut edges = BTreeSet::new();
    for node in nodes {
        let id = text(node, "id")?;
        let Some(from) = ids.get(id) else { continue };
        if !seen.insert(id.to_string()) {
            return Err(format!("duplicate resolve node {id}"));
        }
        for dep in array(node, "deps")? {
            let target = text(dep, "pkg")?;
            if !packages.contains_key(target) {
                return Err(format!("dependency has unknown identity {target}"));
            }
            let Some(to) = ids.get(target) else { continue };
            let kinds = array(dep, "dep_kinds")?;
            if kinds.is_empty() {
                return Err("dependency has no kind".into());
            }
            for k in kinds {
                let kind = match k.get("kind") {
                    Some(Value::Null) => "normal",
                    Some(Value::String(s)) if s == "dev" => "dev",
                    Some(Value::String(s)) if s == "build" => "build",
                    _ => return Err("invalid metadata dependency kind".into()),
                };
                let target = match k.get("target") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                    _ => return Err("invalid metadata dependency target".into()),
                };
                edges.insert((from.clone(), to.clone(), kind.to_string(), target));
            }
        }
    }
    if seen.len() != ids.len() {
        return Err("metadata lacks workspace resolve nodes".into());
    }
    for e in allow.difference(&edges) {
        findings.push(finding(
            "ARCH-STALE-ALLOW",
            "error",
            edge_subject(e),
            "Allowed dependency is absent from the analyzed configuration".into(),
            "Remove the permission or analyze the configuration that uses it.",
        ));
    }
    let today = if exceptions.is_empty() {
        None
    } else {
        let days = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| format!("system clock precedes Unix epoch: {e}"))?
            .as_secs()
            / 86_400;
        Some(i64::try_from(days).map_err(|_| "system clock out of range")?)
    };
    for (e, expiry) in &exceptions {
        let expired =
            expiry_day(expiry).ok_or("invalid expiry")? < today.ok_or("missing current date")?;
        if expired || !edges.contains(e) {
            findings.push(finding(
                if expired {
                    "ARCH-EXPIRED-EXCEPTION"
                } else {
                    "ARCH-UNUSED-EXCEPTION"
                },
                "error",
                edge_subject(e),
                format!(
                    "Exception {}: {e:?}",
                    if expired { "expired" } else { "is unused" }
                ),
                "Remove or revise the exception through human review.",
            ));
        }
    }
    for e in &edges {
        if allow.contains(e) {
            continue;
        }
        let valid = exceptions
            .get(e)
            .is_some_and(|s| expiry_day(s).is_some_and(|d| Some(d) >= today));
        if valid {
            findings.push(finding(
                "ARCH-EXCEPTION-PENDING-REVIEW",
                "warning",
                edge_subject(e),
                "Exact exception applies; human review is pending".into(),
                "Obtain verifiable human approval before integration.",
            ));
        } else {
            findings.push(finding(
                DENIED,
                "error",
                edge_subject(e),
                "Workspace dependency is not permitted".into(),
                "Remove the dependency or request a reviewed policy change.",
            ));
        }
    }
    findings.sort_by_key(|f| {
        (
            f["rule"].as_str().unwrap_or("").to_string(),
            f["subject"].to_string(),
        )
    });
    Ok(findings)
}
fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let mut json_output = false;
    let mut positional = Vec::new();
    for arg in args.by_ref() {
        if arg == "--json" {
            json_output = true;
        } else {
            positional.push(arg);
        }
    }
    let result = if positional.len() > 2 {
        Err("usage: workspace-inventory [--json] [manifest [policy]]".into())
    } else {
        analyze(
            Path::new(positional.first().map_or("Cargo.toml", String::as_str)),
            Path::new(
                positional
                    .get(1)
                    .map_or("architecture-policy.json", String::as_str),
            ),
        )
    };
    let (outcome, findings, code) = match result {
        Ok(f) => {
            let failed = f.iter().any(|v| v["severity"] == "error");
            (
                if failed { "violation" } else { "success" },
                f,
                if failed { 1 } else { 0 },
            )
        }
        Err(e) => (
            "analysis_error",
            vec![finding(
                "ARCH-ANALYSIS-ERROR",
                "error",
                json!({"analysis":"workspace"}),
                e,
                "Fix the policy or metadata prerequisite and rerun the check.",
            )],
            2,
        ),
    };
    if json_output {
        println!(
            "{}",
            json!({"format_version":1,"outcome":outcome,"context":CONTEXT,"findings":findings})
        );
    } else {
        println!("{outcome}: {CONTEXT}");
        for f in &findings {
            println!(
                "{} [{}] {}: {} | remediation: {} | context: {}",
                f["rule"].as_str().unwrap(),
                f["severity"].as_str().unwrap(),
                f["subject"],
                f["message"].as_str().unwrap(),
                f["remediation"].as_str().unwrap(),
                f["context"].as_str().unwrap()
            );
        }
    }
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::expiry_day;

    #[test]
    fn expiry_dates_are_utc_days_with_gregorian_leap_years() {
        assert_eq!(expiry_day("1969-12-31"), Some(-1));
        assert_eq!(expiry_day("1970-01-01"), Some(0));
        assert_eq!(expiry_day("2000-03-01"), Some(11_017));
        assert_eq!(expiry_day("2000-02-29"), Some(11_016));
        assert_eq!(expiry_day("2100-02-29"), None);
    }
}
