use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(dependencies: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nestlet-policy-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("Cargo.toml"),
            "[workspace]\nmembers = [\"alpha\", \"beta\"]\nresolver = \"3\"\n",
        )
        .unwrap();
        for name in ["alpha", "beta"] {
            fs::create_dir_all(path.join(name).join("src")).unwrap();
            fs::write(path.join(name).join("src/lib.rs"), "").unwrap();
            fs::write(
                path.join(name).join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{}",
                    if name == "alpha" { dependencies } else { "" }
                ),
            )
            .unwrap();
        }
        let result = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args(["generate-lockfile", "--offline", "--manifest-path"])
            .arg(path.join("Cargo.toml"))
            .env("CARGO_HOME", path.join("cargo-home"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        Self(path)
    }
    fn run(&self, policy: &Value, json_mode: bool, missing: bool) -> Output {
        fs::write(self.0.join("policy.json"), policy.to_string()).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_workspace-inventory"));
        if json_mode {
            cmd.arg("--json");
        }
        cmd.arg(self.0.join(if missing {
            "missing.toml"
        } else {
            "Cargo.toml"
        }))
        .arg(self.0.join("policy.json"))
        .env("CARGO_HOME", self.0.join("cargo-home"));
        cmd.output().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn policy() -> Value {
    json!({"version":1,"packages":[{"name":"alpha","classification":"tool","owner":"team"},{"name":"beta","classification":"lib","owner":"team"}],"allow":[],"exceptions":[]})
}
fn edge(kind: &str) -> Value {
    json!({"from":"alpha","to":"beta","kind":kind,"target":null})
}
fn exception(expires: &str) -> Value {
    json!({"rule":"ARCH-DENIED-EDGE","from":"alpha","to":"beta","kind":"normal","target":null,"owner":"team","reason":"fixture","expires":expires})
}
fn check(f: &Fixture, p: &Value, code: i32) -> Value {
    let out = f.run(p, true, false);
    assert_eq!(
        out.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn has(v: &Value, rule: &str) -> bool {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["rule"] == rule)
}
#[test]
fn inventory_and_kinds_and_aliases() {
    for (section, kind) in [
        ("dependencies", "normal"),
        ("dev-dependencies", "dev"),
        ("build-dependencies", "build"),
    ] {
        let f = Fixture::new(&format!(
            "[{section}]\nrenamed = {{ package = \"beta\", path = \"../beta\" }}\n"
        ));
        let mut p = policy();
        let v = check(&f, &p, 1);
        assert!(has(&v, "ARCH-DENIED-EDGE"));
        assert_eq!(v["findings"][0]["subject"], edge(kind));
        p["allow"] = json!([edge(kind)]);
        check(&f, &p, 0);
        p["packages"] = json!([{ "name":"alpha","classification":"tool","owner":"team"},{"name":"ghost","classification":"lib","owner":"team"}]);
        p["allow"] = json!([]);
        let v = check(&f, &p, 1);
        assert!(has(&v, "ARCH-UNREGISTERED") && has(&v, "ARCH-STALE-PACKAGE"));
    }
}
#[test]
fn configuration_scope_and_stale_permissions() {
    let f = Fixture::new(
        "[dependencies]\nrenamed = { package = \"beta\", path = \"../beta\", optional = true }\n[target.'cfg(windows)'.dev-dependencies]\nbeta = { path = \"../beta\" }\n",
    );
    let mut p = policy();
    let mut windows = edge("dev");
    windows["target"] = json!("cfg(windows)");
    p["allow"] = json!([windows.clone()]);
    check(&f, &p, 0);
    p["allow"] = json!([windows, edge("normal")]);
    let v = check(&f, &p, 1);
    assert!(has(&v, "ARCH-STALE-ALLOW"));
}
#[test]
fn exceptions_and_malformed_policy() {
    let f = Fixture::new("[dependencies]\nbeta = { path = \"../beta\" }\n");
    let mut p = policy();
    p["exceptions"] = json!([exception("9999-12-31")]);
    let v = check(&f, &p, 0);
    assert!(has(&v, "ARCH-EXCEPTION-PENDING-REVIEW"));
    p["exceptions"] = json!([exception("2000-01-01")]);
    let v = check(&f, &p, 1);
    assert!(has(&v, "ARCH-EXPIRED-EXCEPTION") && has(&v, "ARCH-DENIED-EDGE"));
    let mut unused = exception("9999-12-31");
    unused["kind"] = json!("dev");
    p["exceptions"] = json!([unused]);
    assert!(has(&check(&f, &p, 1), "ARCH-UNUSED-EXCEPTION"));
    for bad in [
        exception("2023-02-29"),
        {
            let mut e = exception("9999-12-31");
            e["from"] = json!("*");
            e
        },
        {
            let mut e = exception("9999-12-31");
            e["reason"] = json!("");
            e
        },
    ] {
        p["exceptions"] = json!([bad]);
        assert!(has(&check(&f, &p, 2), "ARCH-ANALYSIS-ERROR"));
    }
    p["exceptions"] = json!([exception("9999-12-31"), exception("9999-12-31")]);
    check(&f, &p, 2);
    p["exceptions"] = json!([exception("9999-12-31")]);
    p["allow"] = json!([edge("normal")]);
    check(&f, &p, 2);
    p = policy();
    p["packages"][1]["name"] = json!("alpha");
    check(&f, &p, 2);
}
#[test]
fn error_and_human_json_equivalence() {
    let f = Fixture::new("[dependencies]\nbeta = { path = \"../beta\" }\n");
    let p = policy();
    let a = f.run(&p, true, false);
    let b = f.run(&p, false, false);
    assert_eq!(a.status.code(), Some(1));
    assert_eq!(b.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&a.stdout).unwrap();
    let human = String::from_utf8(b.stdout).unwrap();
    assert_eq!(v["format_version"], 1);
    assert_eq!(v["outcome"], "violation");
    for finding in v["findings"].as_array().unwrap() {
        for key in ["rule", "severity", "message", "remediation", "context"] {
            assert!(
                human.contains(finding[key].as_str().unwrap()),
                "{key}: {human}"
            );
        }
        assert!(human.contains(&finding["subject"].to_string()));
    }
    let again = f.run(&p, true, false);
    assert_eq!(a.stdout, again.stdout);
    let out = f.run(&p, true, true);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["outcome"], "analysis_error");
    assert!(has(&v, "ARCH-ANALYSIS-ERROR"));
}

#[test]
fn malformed_and_duplicate_json_fail_closed() {
    let f = Fixture::new("");
    for source in [
        "{",
        r#"{"version":1,"version":1,"packages":[],"allow":[],"exceptions":[]}"#,
    ] {
        fs::write(f.0.join("policy.json"), source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_workspace-inventory"))
            .arg("--json")
            .arg(f.0.join("Cargo.toml"))
            .arg(f.0.join("policy.json"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(has(&v, "ARCH-ANALYSIS-ERROR"));
    }
}

#[test]
fn target_conditions_are_distinct_for_exceptions_and_permissions() {
    let f = Fixture::new(
        "[target.'cfg(windows)'.dependencies]\nbeta = { path = \"../beta\" }\n[target.'cfg(unix)'.dependencies]\nbeta = { path = \"../beta\" }\n",
    );
    let mut windows = edge("normal");
    windows["target"] = json!("cfg(windows)");
    let mut unix = edge("normal");
    unix["target"] = json!("cfg(unix)");
    let mut ex = exception("9999-12-31");
    ex["target"] = json!("cfg(windows)");
    let mut p = policy();
    p["exceptions"] = json!([ex]);
    let result = check(&f, &p, 1);
    let findings = result["findings"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "ARCH-EXCEPTION-PENDING-REVIEW" && f["subject"] == windows)
    );
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "ARCH-DENIED-EDGE" && f["subject"] == unix)
    );
    let human = f.run(&p, false, false);
    let human = String::from_utf8(human.stdout).unwrap();
    for finding in findings {
        assert!(human.contains(&finding["subject"].to_string()));
        assert!(human.contains(finding["rule"].as_str().unwrap()));
    }
    p["exceptions"] = json!([]);
    p["allow"] = json!([windows.clone()]);
    let result = check(&f, &p, 1);
    assert!(
        result["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "ARCH-DENIED-EDGE" && f["subject"] == unix)
    );
    p["allow"] = json!([windows, unix]);
    check(&f, &p, 0);
    p["allow"][0]["target"] = Value::Null;
    let result = check(&f, &p, 1);
    assert!(has(&result, "ARCH-STALE-ALLOW") && has(&result, "ARCH-DENIED-EDGE"));
}

#[test]
fn unavailable_cargo_is_analysis_error() {
    let f = Fixture::new("");
    fs::write(f.0.join("policy.json"), policy().to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_workspace-inventory"))
        .arg("--json")
        .arg(f.0.join("Cargo.toml"))
        .arg(f.0.join("policy.json"))
        .env("CARGO", f.0.join("not-installed-cargo"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["outcome"], "analysis_error");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("cannot execute cargo metadata")
    );
}

#[cfg(unix)]
#[test]
fn invalid_metadata_is_analysis_error() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("");
    let cargo = f.0.join("invalid-cargo");
    fs::write(&cargo, "#!/bin/sh\nprintf 'not-json'\n").unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(f.0.join("policy.json"), policy().to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_workspace-inventory"))
        .arg("--json")
        .arg(f.0.join("Cargo.toml"))
        .arg(f.0.join("policy.json"))
        .env("CARGO", cargo)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["outcome"], "analysis_error");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("invalid cargo metadata")
    );
}
