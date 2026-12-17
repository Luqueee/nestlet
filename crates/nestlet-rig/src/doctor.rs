//! Read-only check of every node. One probe script runs on the node (locally through `sh`, remotely
//! through `ssh`) and prints `key=value` facts; `evaluate` judges them against the node's budget.

use crate::config::Node;
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};

const PROBE: &str = r#"
echo cpus=$(nproc)
echo mem_available_mb=$(awk '/MemAvailable/ {print int($2/1024)}' /proc/meminfo)
if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then echo kvm=yes; else echo kvm=no; fi
PATH="$PATH:/usr/local/sbin:/usr/sbin:/sbin"
for t in qemu-system-x86_64 qemu-img mkfs.ext4 debugfs; do
  if command -v $t >/dev/null 2>&1; then echo "tool_$t=yes"; else echo "tool_$t=no"; fi
done
if unshare -Urm true 2>/dev/null; then echo userns=yes; else echo userns=no; fi
if grep -qw overlay /proc/filesystems; then echo overlay=yes; else echo overlay=no; fi
if [ -r "$1" ]; then echo env_file=yes; else echo env_file=no; fi
if [ -d "$2" ]; then echo workdir=yes; else echo workdir=no; fi
if [ -x "$2/bin/nestlet-host" ]; then
  echo host_bin=yes
  # a missing library or glibc symbol version shows up as "not found"
  echo host_libs_missing=$(ldd "$2/bin/nestlet-host" 2>&1 | grep -c "not found")
else
  echo host_bin=no
fi
if [ -x "$2/bin/nestlet-host-fault" ]; then
  echo fault_host_libs_missing=$(ldd "$2/bin/nestlet-host-fault" 2>&1 | grep -c "not found")
fi
echo glibc=$(ldd --version 2>&1 | head -1)
echo qemu_running=$(pgrep -c qemu-system 2>/dev/null || true)
"#;

pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Runs the probe on the node and returns its facts.
pub fn probe(node: &Node) -> Result<HashMap<String, String>, String> {
    let args = format!(
        "sh -s -- {} {}",
        quote(&node.env_file),
        quote(&node.workdir)
    );
    let mut command = match &node.ssh {
        Some(destination) => {
            let mut ssh = Command::new("ssh");
            ssh.args([
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "--",
                destination,
                &args,
            ]);
            ssh
        }
        None => {
            let mut sh = Command::new("sh");
            sh.args(["-c", &args]);
            sh
        }
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!(
                "cannot start {}: {error}",
                if node.ssh.is_some() { "ssh" } else { "sh" }
            )
        })?;
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(PROBE.as_bytes())
        .map_err(|e| e.to_string())?;
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "probe failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.trim().to_owned()))
        .collect())
}

fn yes(facts: &HashMap<String, String>, key: &str) -> bool {
    facts.get(key).is_some_and(|value| value == "yes")
}

fn number(facts: &HashMap<String, String>, key: &str) -> Option<u32> {
    facts.get(key)?.parse().ok()
}

pub fn evaluate(node: &Node, facts: &HashMap<String, String>) -> Vec<Check> {
    let mut checks = Vec::new();
    let mut add = |name, ok, detail: String| checks.push(Check { name, ok, detail });
    add(
        "kvm",
        yes(facts, "kvm"),
        "/dev/kvm readable and writable".into(),
    );
    add(
        "qemu",
        yes(facts, "tool_qemu-system-x86_64"),
        "qemu-system-x86_64 on PATH".into(),
    );
    add(
        "qemu-img",
        yes(facts, "tool_qemu-img"),
        "qemu-img on PATH".into(),
    );
    add(
        "e2fsprogs",
        yes(facts, "tool_mkfs.ext4") && yes(facts, "tool_debugfs"),
        "mkfs.ext4 and debugfs on PATH (sbin included)".into(),
    );
    add(
        "namespaces",
        yes(facts, "userns"),
        "unprivileged user and mount namespaces".into(),
    );
    add(
        "overlay",
        yes(facts, "overlay"),
        "overlayfs in the kernel".into(),
    );
    add(
        "env-file",
        yes(facts, "env_file"),
        format!("{} readable", node.env_file),
    );
    add(
        "workdir",
        yes(facts, "workdir"),
        format!("{} exists", node.workdir),
    );
    if node.ssh.is_some() {
        add(
            "host-binary",
            yes(facts, "host_bin"),
            format!(
                "{}/bin/nestlet-host installed (run `nestlet-rig sync`)",
                node.workdir
            ),
        );
        let missing = number(facts, "host_libs_missing");
        add(
            "host-libraries",
            missing == Some(0),
            format!(
                "nestlet-host resolves its libraries and glibc symbols here ({})",
                facts.get("glibc").map_or("glibc unknown", String::as_str)
            ),
        );
    }
    // Only a node synced for fault scenarios has this second host; its absence is not a failure.
    if node.ssh.is_some()
        && let Some(missing) = number(facts, "fault_host_libs_missing")
    {
        add(
            "fault-host-libraries",
            missing == 0,
            "nestlet-host-fault resolves its libraries and glibc symbols here".to_string(),
        );
    }
    let cpus = number(facts, "cpus");
    add(
        "cpu-budget",
        cpus.is_some_and(|have| node.cpus <= have),
        format!(
            "budget {} of {} vCPU",
            node.cpus,
            cpus.map_or("?".into(), |c| c.to_string())
        ),
    );
    let memory = number(facts, "mem_available_mb");
    add(
        "memory-budget",
        memory.is_some_and(|have| node.memory_mb <= have),
        format!(
            "budget {} MiB of {} MiB available",
            node.memory_mb,
            memory.map_or("?".into(), |m| m.to_string())
        ),
    );
    let running = number(facts, "qemu_running").unwrap_or(0);
    add(
        "no-leftover-qemu",
        running == 0,
        format!("{running} qemu-system processes running (none are killed)"),
    );
    checks
}

/// Prints one line per check and returns whether every node passed.
pub fn run(nodes: &[Node]) -> bool {
    let mut all = true;
    for node in nodes {
        println!(
            "{} ({} slots{})",
            node.name,
            node.slots(),
            node.ssh
                .as_deref()
                .map_or(String::new(), |d| format!(", ssh {d}"))
        );
        match probe(node) {
            Err(error) => {
                println!("  FAIL    reach: {error}");
                all = false;
            }
            Ok(facts) => {
                for check in evaluate(node, &facts) {
                    println!(
                        "  {:<7} {}: {}",
                        if check.ok { "ok" } else { "FAIL" },
                        check.name,
                        check.detail
                    );
                    all &= check.ok;
                }
            }
        }
    }
    all
}
