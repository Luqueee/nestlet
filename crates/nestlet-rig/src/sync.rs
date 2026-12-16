//! Installs what a remote node needs under its work directory: `bin/` (this rig, `nestlet-host`,
//! the Go runner), `api/conformance/` and, with `lab`, the pieces of the lab the environment file
//! points at, with an environment file rewritten to the node's paths.

use crate::config::Node;
use crate::transport::ssh::quote;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Sources {
    pub rig: PathBuf,
    pub host: PathBuf,
    pub go_runner: PathBuf,
    pub scenarios: PathBuf,
}

fn run(what: &str, command: &mut Command) -> Result<(), String> {
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{what} failed ({status})")),
        Err(error) => Err(format!("{what}: {error}")),
    }
}

fn ssh(destination: &str, script: &str) -> Result<(), String> {
    run(
        "ssh",
        Command::new("ssh").args(["-o", "BatchMode=yes", "--", destination, script]),
    )
}

/// `rsync -a` of `sources` into `to` on the node (created when missing).
fn rsync(destination: &str, sources: &[&Path], to: &str) -> Result<(), String> {
    let mut command = Command::new("rsync");
    command
        .args([
            "-a",
            "--no-owner",
            "--no-group",
            "-s",
            "--mkpath",
            "-e",
            "ssh -o BatchMode=yes",
        ])
        .args(sources)
        .arg(format!("{destination}:{to}"));
    run("rsync", &mut command)
}

/// The `NESTLET_*` variables the lab environment file exports, as `(name, value)`.
pub fn lab_variables(env_file: &Path) -> Result<Vec<(String, String)>, String> {
    // A clean environment: only what the file itself exports, not what this shell happens to have.
    let output = Command::new("env")
        .args(["-i", "sh", "-c", r#". "$1" >/dev/null && env"#, "sh"])
        .arg(env_file)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "cannot read {}: {}",
            env_file.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut found: Vec<(String, String)> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.starts_with("NESTLET_") && !k.starts_with("NESTLET_RIG_"))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    found.sort();
    Ok(found)
}

pub fn run_node(node: &Node, sources: &Sources, lab_env_file: Option<&Path>) -> Result<(), String> {
    let destination = node.ssh.as_deref().ok_or("sync is for SSH nodes")?;
    let workdir = &node.workdir;
    ssh(
        destination,
        &format!("mkdir -p {}", quote(&format!("{workdir}/bin"))),
    )?;
    for (source, name) in [
        (&sources.rig, "nestlet-rig"),
        (&sources.host, "nestlet-host"),
        (&sources.go_runner, "nestlet-conformance-go"),
    ] {
        rsync(destination, &[source], &format!("{workdir}/bin/{name}"))?;
    }
    let mut scenarios = sources.scenarios.clone().into_os_string();
    scenarios.push("/");
    run(
        "rsync",
        Command::new("rsync")
            .args([
                "-a",
                "--no-owner",
                "--no-group",
                "-s",
                "--mkpath",
                "--delete",
                "-e",
                "ssh -o BatchMode=yes",
            ])
            .arg(scenarios)
            .arg(format!("{destination}:{workdir}/api/conformance/")),
    )?;
    let Some(env_file) = lab_env_file else {
        return Ok(());
    };
    let variables = lab_variables(env_file)?;
    let disk_ids: Vec<&str> = variables
        .iter()
        .filter(|(k, _)| k == "NESTLET_SYSTEM_DISK_ID" || k == "NESTLET_BUILD_DISK_ID")
        .map(|(_, v)| v.as_str())
        .collect();
    // Debian's non-login ssh PATH lacks the sbin directories where mkfs.ext4 and debugfs live.
    let mut exports = String::from("export PATH=\"$PATH:/usr/local/sbin:/usr/sbin:/sbin\"\n");
    for (name, value) in &variables {
        let path = Path::new(value);
        let remote = if name == "NESTLET_HOST_BIN" {
            format!("{workdir}/bin/nestlet-host")
        } else if path.is_absolute() && path.exists() {
            let base = path
                .file_name()
                .and_then(|b| b.to_str())
                .ok_or_else(|| format!("{name}: {value} has no file name"))?;
            let to = format!("{workdir}/lab/{}/{base}", name.to_ascii_lowercase());
            if name == "NESTLET_SYSTEM_DISK_STORE" {
                // Only the disks the tests name; the rest of a store is other runs' leftovers.
                let mut files = Vec::new();
                for id in &disk_ids {
                    for extension in ["qcow2", "json"] {
                        files.push(path.join("disks").join(format!("{id}.{extension}")));
                    }
                }
                let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
                rsync(destination, &refs, &format!("{to}/disks/"))?;
            } else if path.is_dir() {
                let mut source = path.as_os_str().to_owned();
                source.push("/");
                run(
                    "rsync",
                    Command::new("rsync")
                        .args([
                            "-a",
                            "--no-owner",
                            "--no-group",
                            "-s",
                            "--mkpath",
                            "-e",
                            "ssh -o BatchMode=yes",
                        ])
                        .arg(source)
                        .arg(format!("{destination}:{to}/")),
                )?;
            } else {
                rsync(destination, &[path], &to)?;
            }
            to
        } else {
            value.clone()
        };
        exports.push_str(&format!("export {name}={}\n", quote(&remote)));
    }
    let mut child = Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            "--",
            destination,
            &format!("cat > {}", quote(&node.env_file)),
        ])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut child.stdin.take().expect("piped"), exports.as_bytes())
        .map_err(|e| e.to_string())?;
    if !child.wait().map_err(|e| e.to_string())?.success() {
        return Err("writing the environment file failed".into());
    }
    Ok(())
}
