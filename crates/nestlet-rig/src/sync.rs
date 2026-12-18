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
    /// The host built with `--features fault-injection`, installed as `nestlet-host-fault`.
    pub fault_host: Option<PathBuf>,
    pub go_runner: PathBuf,
    pub scenarios: PathBuf,
}

fn run(what: &str, command: &mut Command) -> Result<(), String> {
    // rsync reads the run's private binaries: it holds them even if this process is killed.
    crate::rundir::keep_alive_all(command);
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
        .filter(|(k, _)| {
            (k.starts_with("NESTLET_") && !k.starts_with("NESTLET_RIG_")) || *k == "XDG_DATA_HOME"
        })
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    found.sort();
    Ok(found)
}

/// Held while this process changes the node's shared `bin/` and `api/conformance/`. Concurrent runs
/// of this coordinator machine take turns: `rsync --delete` of one would otherwise remove the
/// temporary files of another's copy. Runs from other machines are not covered.
fn node_lock(node: &Node) -> Result<crate::rundir::Lock, String> {
    let state =
        crate::config::state_dir(|name| std::env::var(name).ok()).map_err(|e| e.to_string())?;
    let name: String = node
        .name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    crate::rundir::Lock::acquire(&state.join(format!("locks/sync-{name}.lock")))
        .map_err(|e| format!("locking the sync of {}: {e}", node.name))
}

/// Install coordinator-built guest programs without running a compiler on the node.
pub(crate) fn guest_binaries(
    node: &Node,
    binaries: &crate::guest_build::GuestBinaries,
) -> Result<(), String> {
    let destination = node.ssh.as_deref().ok_or("sync is for SSH nodes")?;
    let _lock = node_lock(node)?;
    for (source, name) in [
        (binaries.agent.as_path(), "nestlet-agent"),
        (binaries.oci_prepare.as_path(), "nestlet-oci-prepare"),
        (binaries.workload.as_path(), "nestlet-conformance-workload"),
        (
            binaries.fixture_script.as_path(),
            "nestlet-oci-fixture-build",
        ),
    ] {
        rsync(
            destination,
            &[source],
            &format!("{}/bin/{name}", node.workdir),
        )?;
    }
    Ok(())
}

pub fn run_node(node: &Node, sources: &Sources, lab_env_file: Option<&Path>) -> Result<(), String> {
    run_node_in(node, sources, lab_env_file, "lab")
}

pub(crate) fn run_prepared(
    node: &Node,
    sources: &Sources,
    lab_env_file: &Path,
    identity: &str,
) -> Result<(), String> {
    run_node_in(
        node,
        sources,
        Some(lab_env_file),
        &format!("rig-prepared-v2/entries/{identity}"),
    )
}

fn run_node_in(
    node: &Node,
    sources: &Sources,
    lab_env_file: Option<&Path>,
    lab_dir: &str,
) -> Result<(), String> {
    let destination = node.ssh.as_deref().ok_or("sync is for SSH nodes")?;
    let _lock = node_lock(node)?;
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
    let fault = quote(&format!("{workdir}/bin/nestlet-host-fault"));
    match &sources.fault_host {
        Some(host) => rsync(
            destination,
            &[host],
            &format!("{workdir}/bin/nestlet-host-fault"),
        )?,
        // A copy from an earlier run must not serve this one's fault scenarios.
        None => ssh(destination, &format!("rm -f {fault}"))?,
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
    ssh(
        destination,
        &format!("mkdir -p {}", quote(&format!("{workdir}/{lab_dir}"))),
    )?;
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
            let to = format!("{workdir}/{lab_dir}/{}/{base}", name.to_ascii_lowercase());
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

pub(crate) fn prune(node: &Node) -> Result<(), String> {
    let destination = node.ssh.as_deref().ok_or("cleanup requires SSH")?;
    ssh(
        destination,
        &format!(
            "{} cache-prune {}",
            quote(&format!("{}/bin/nestlet-rig", node.workdir)),
            quote(&node.workdir)
        ),
    )
}

/// Files a synced lab must reproduce byte for byte: each local path with the shell expression naming
/// its remote copy (valid after sourcing the remote environment file).
fn lab_files(env_file: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let vars: std::collections::BTreeMap<_, _> = lab_variables(env_file)?.into_iter().collect();
    let get = |name| {
        vars.get(name)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{name} is missing"))
    };
    let store = Path::new(get("NESTLET_SYSTEM_DISK_STORE")?);
    let mut files = vec![
        (
            nestlet_runtime::install::guest_dir(Path::new(get("XDG_DATA_HOME")?))
                .join(nestlet_runtime::install::INITRAMFS),
            format!(
                "$XDG_DATA_HOME/nestlet/guest/{}/{}",
                nestlet_runtime::install::VERSION,
                nestlet_runtime::install::INITRAMFS
            ),
        ),
        // The generated OCI fixture: a truncated or stale copy would pass every disk check.
        (
            PathBuf::from(get("NESTLET_OCI_ARCHIVE")?),
            "$NESTLET_OCI_ARCHIVE".to_owned(),
        ),
    ];
    for key in ["NESTLET_SYSTEM_DISK_ID", "NESTLET_BUILD_DISK_ID"] {
        let id = get(key)?;
        for ext in ["qcow2", "json"] {
            files.push((
                store.join("disks").join(format!("{id}.{ext}")),
                format!("$NESTLET_SYSTEM_DISK_STORE/disks/${key}.{ext}"),
            ));
        }
    }
    Ok(files)
}

/// Refuse a synced lab unless the remote derived disks, initramfs and OCI archive match the local copies.
pub(crate) fn verify_lab(node: &Node, env_file: &Path) -> Result<(), String> {
    let files = lab_files(env_file)?;
    let expected: Vec<String> = files
        .iter()
        .map(|(p, _)| crate::digest::file(p).map_err(|e| format!("{}: {e}", p.display())))
        .collect::<Result<_, _>>()?;
    let destination = node.ssh.as_deref().ok_or("verification requires SSH")?;
    let remote: Vec<String> = files.iter().map(|(_, r)| format!("\"{r}\"")).collect();
    let script = format!(
        "set -eu; . {}; sha256sum -- {}",
        quote(&node.env_file),
        remote.join(" ")
    );
    let output = Command::new("ssh")
        .args(["-o", "BatchMode=yes", "--", destination, &script])
        .output()
        .map_err(|e| format!("ssh: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "verifying synced lab on {}: {}",
            node.name,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let got: Vec<&str> = std::str::from_utf8(&output.stdout)
        .map_err(|e| e.to_string())?
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    if got.iter().copied().ne(expected.iter().map(String::as_str)) {
        return Err(format!("synced guest fixtures differ on {}", node.name));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_covers_the_generated_oci_archive() {
        let dir = std::env::temp_dir().join(format!("rig-lab-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = dir.join("env");
        let mut text = String::new();
        for (k, v) in [
            ("NESTLET_SYSTEM_DISK_STORE", "/store"),
            ("NESTLET_SYSTEM_DISK_ID", "sys"),
            ("NESTLET_BUILD_DISK_ID", "bld"),
            ("XDG_DATA_HOME", "/rd"),
            ("NESTLET_OCI_ARCHIVE", "/gen/oci-fixture.tar"),
        ] {
            text.push_str(&format!("export {k}='{v}'\n"));
        }
        std::fs::write(&env, text).unwrap();
        let files = lab_files(&env).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(files.contains(&(
            PathBuf::from("/gen/oci-fixture.tar"),
            "$NESTLET_OCI_ARCHIVE".to_owned()
        )));
        assert!(files.contains(&(
            PathBuf::from("/store/disks/bld.json"),
            "$NESTLET_SYSTEM_DISK_STORE/disks/$NESTLET_BUILD_DISK_ID.json".to_owned()
        )));
        assert_eq!(files.len(), 6);
    }
}
