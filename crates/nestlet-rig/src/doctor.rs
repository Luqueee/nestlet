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
PATH="$PATH:/usr/local/sbin:/usr/sbin:/sbin:/usr/libexec:/usr/lib"
for t in qemu-system-x86_64 qemu-img mkfs.ext4 debugfs rsync cpio gzip tar jq sha256sum timeout flock passt; do
  if command -v $t >/dev/null 2>&1; then echo "tool_$t=yes"; else echo "tool_$t=no"; fi
done
if unshare -Urm true 2>/dev/null; then echo userns=yes; else echo userns=no; fi
if grep -qw overlay /proc/filesystems; then echo overlay=yes; else echo overlay=no; fi
if [ -r "$1" ]; then echo env_file=yes; else echo env_file=no; fi
if [ -d "$2" ]; then echo workdir=yes; else echo workdir=no; fi
if [ -x "$2/bin/nestletd" ]; then
  echo host_bin=yes
  # a missing library or glibc symbol version shows up as "not found"
  echo host_libs_missing=$(ldd "$2/bin/nestletd" 2>&1 | grep -c "not found")
else
  echo host_bin=no
fi
if [ -x "$2/bin/nestletd-fault" ]; then
  echo fault_host_libs_missing=$(ldd "$2/bin/nestletd-fault" 2>&1 | grep -c "not found")
fi
echo glibc=$(ldd --version 2>&1 | head -1)
echo qemu_running=$(pgrep -c qemu-system 2>/dev/null || true)
"#;

/// Tools every node needs besides QEMU and e2fsprogs: check name and probe key. `flock` guards the
/// remote cache, so only SSH nodes need it.
const TOOLS: [(&str, &str); 10] = [
    ("tool-rsync", "rsync"),
    ("tool-cpio", "cpio"),
    ("tool-gzip", "gzip"),
    ("tool-tar", "tar"),
    ("tool-jq", "jq"),
    ("tool-sha256sum", "sha256sum"),
    ("tool-timeout", "timeout"),
    ("tool-flock", "flock"),
    // The user-mode network of NAT scenarios (sbin included through the e2fsprogs PATH).
    ("tool-passt", "passt"),
    // The directory mounts of volume scenarios (looked up like the host does, outside PATH too).
    ("tool-virtiofsd", "virtiofsd"),
];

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
    for (name, tool) in TOOLS {
        if tool != "flock" || node.ssh.is_some() {
            add(
                name,
                yes(facts, &format!("tool_{tool}")),
                format!("{tool} on PATH"),
            );
        }
    }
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
                "{}/bin/nestletd installed (run `nestlet-rig sync`)",
                node.workdir
            ),
        );
        let missing = number(facts, "host_libs_missing");
        add(
            "host-libraries",
            missing == Some(0),
            format!(
                "nestletd resolves its libraries and glibc symbols here ({})",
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
            "nestletd-fault resolves its libraries and glibc symbols here".to_string(),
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

/// What the machine running the rig has for building guest binaries (see `guest_build`).
pub struct Coordinator {
    pub cargo: bool,
    pub musl_target: bool,
    pub musl_linker: bool,
    pub zigbuild: bool,
    pub zig: bool,
    pub musl_cc: bool,
}

pub fn probe_coordinator() -> Coordinator {
    use crate::guest_build::{has_musl_linker, succeeds};
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let musl_target = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| {
            std::path::Path::new(String::from_utf8_lossy(&o.stdout).trim())
                .join("lib/rustlib/x86_64-unknown-linux-musl")
                .is_dir()
        });
    let zig = succeeds(Command::new("zig").arg("version"));
    Coordinator {
        cargo: succeeds(Command::new(&cargo).arg("--version")),
        musl_target,
        musl_linker: has_musl_linker(),
        zigbuild: succeeds(Command::new(&cargo).args(["zigbuild", "--help"])),
        zig,
        musl_cc: std::env::var_os("CC_x86_64_unknown_linux_musl").is_some()
            || succeeds(Command::new("musl-gcc").arg("--version")),
    }
}

pub fn evaluate_coordinator(c: &Coordinator) -> Vec<Check> {
    let check = |name, ok, detail: &str| Check {
        name,
        ok,
        detail: detail.into(),
    };
    vec![
        check("cargo", c.cargo, "cargo runs"),
        check(
            "musl-target",
            c.musl_target,
            "the x86_64-unknown-linux-musl Rust target is installed (rustup target add)",
        ),
        check(
            "musl-toolchain",
            c.musl_linker || (c.zigbuild && c.zig),
            "a musl linker (CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER, CC_x86_64_unknown_linux_musl or musl-gcc) or zig with cargo-zigbuild",
        ),
        check(
            "workload-compiler",
            c.zig || c.musl_cc,
            "zig, musl-gcc or CC_x86_64_unknown_linux_musl compiles the OCI conformance workload",
        ),
    ]
}

/// Prints one line per check and returns whether the coordinator and every node passed.
pub fn run(nodes: &[Node]) -> bool {
    println!("coordinator");
    let mut all = true;
    for check in evaluate_coordinator(&probe_coordinator()) {
        println!(
            "  {:<7} {}: {}",
            if check.ok { "ok" } else { "FAIL" },
            check.name,
            check.detail
        );
        all &= check.ok;
    }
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
