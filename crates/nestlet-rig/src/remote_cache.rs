//! Managed remote copies: a lock survives until the remote agent and its workers have exited.

use crate::{config::Node, transport::ssh::quote};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const ROOT: &str = "rig-prepared-v2";
const MARKER: &str = ".nestlet-rig-cache";

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) fn entry(workdir: &str, id: &str) -> String {
    format!("{workdir}/{ROOT}/entries/{id}")
}

pub(crate) fn lock(workdir: &str, id: &str) -> String {
    format!("{workdir}/{ROOT}/locks/{id}.lock")
}

/// The agent takes another shared lock before the coordinator releases its own.
pub(crate) fn agent_lock(node: &Node) -> Option<String> {
    let prefix = format!("{}/{ROOT}/entries/", node.workdir);
    let id = node
        .env_file
        .strip_prefix(&prefix)?
        .strip_suffix("/prepared.env")?;
    valid_id(id).then(|| lock(&node.workdir, id))
}

pub(crate) struct Guard {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Guard {
    pub(crate) fn acquire(node: &Node, id: &str) -> Result<Self, String> {
        Self::acquire_via("ssh", node, id)
    }

    /// `ssh` names the program that runs the lock script (tests substitute one).
    fn acquire_via(ssh: &str, node: &Node, id: &str) -> Result<Self, String> {
        if !valid_id(id) {
            return Err("invalid remote cache identity".into());
        }
        let destination = node.ssh.as_deref().ok_or("remote cache requires SSH")?;
        let root = format!("{}/{ROOT}", node.workdir);
        let script = format!(
            "set -eu; root={}; [ ! -L \"$root\" ]; mkdir -p -- \"$root\"; \
             [ ! -L \"$root/entries\" ] && [ ! -L \"$root/locks\" ]; \
             mkdir -p -- \"$root/entries\" \"$root/locks\"; \
             lock={}; [ ! -L \"$lock\" ]; exec 9>\"$lock\"; \
             flock -s 9; echo shared; \
             while IFS= read -r mode; do case \"$mode\" in \
             exclusive) flock -x 9;; shared) flock -s 9;; *) exit 2;; esac; echo \"$mode\"; done",
            quote(&root),
            quote(&lock(&node.workdir, id))
        );
        let mut child = Command::new(ssh)
            .args([
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "--",
                destination,
                &script,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("starting remote cache protection: {e}"))?;
        let input = child.stdin.take().ok_or("missing cache lock input")?;
        let output = BufReader::new(child.stdout.take().ok_or("missing cache lock output")?);
        let mut guard = Self {
            child,
            input,
            output,
        };
        guard.expect("shared")?;
        Ok(guard)
    }

    fn expect(&mut self, expected: &str) -> Result<(), String> {
        let mut line = String::new();
        self.output
            .read_line(&mut line)
            .map_err(|e| format!("remote cache protection: {e}"))?;
        if line.trim_end() != expected {
            return Err(format!(
                "remote cache protection failed (expected {expected})"
            ));
        }
        Ok(())
    }

    pub(crate) fn mode(&mut self, mode: &str) -> Result<(), String> {
        writeln!(self.input, "{mode}")
            .and_then(|()| self.input.flush())
            .map_err(|e| format!("remote cache protection: {e}"))?;
        self.expect(mode)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ssh(node: &Node, script: &str) -> Result<bool, String> {
    let destination = node.ssh.as_deref().ok_or("remote cache requires SSH")?;
    let status = Command::new("ssh")
        .args(["-o", "BatchMode=yes", "--", destination, script])
        .status()
        .map_err(|e| format!("remote cache: {e}"))?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("remote cache command failed: {status}")),
    }
}

pub(crate) fn ready(node: &Node, id: &str) -> Result<bool, String> {
    let dir = entry(&node.workdir, id);
    let marker = format!("{dir}/{MARKER}");
    ssh(
        node,
        &format!(
            "[ ! -L {0} ] && [ -d {0} ] && [ ! -L {1} ] && [ -f {1} ] && [ \"$(cat -- {1})\" = {2} ]",
            quote(&dir),
            quote(&marker),
            quote(&format!("complete:{id}"))
        ),
    )
}

/// Only create new entries, or resume an interrupted entry that bears our incomplete marker.
pub(crate) fn begin(node: &Node, id: &str) -> Result<(), String> {
    let dir = entry(&node.workdir, id);
    let marker = format!("{dir}/{MARKER}");
    let script = format!(
        "set -eu; d={}; m={}; if mkdir -- \"$d\"; then printf '%s\\n' {} >\"$m\"; else [ ! -L \"$d\" ] && [ ! -L \"$m\" ] && [ -f \"$m\" ] && [ \"$(cat -- \"$m\")\" = {} ]; fi",
        quote(&dir),
        quote(&marker),
        quote(&format!("incomplete:{id}")),
        quote(&format!("incomplete:{id}"))
    );
    if ssh(node, &script)? {
        Ok(())
    } else {
        Err(format!(
            "refusing unmarked or invalid remote cache entry {dir}"
        ))
    }
}

pub(crate) fn complete(node: &Node, id: &str) -> Result<(), String> {
    let marker = format!("{}/{MARKER}", entry(&node.workdir, id));
    let script = format!(
        "set -eu; printf '%s\\n' {} > {}.tmp; mv -f -- {}.tmp {}",
        quote(&format!("complete:{id}")),
        quote(&marker),
        quote(&marker),
        quote(&marker)
    );
    if ssh(node, &script)? {
        Ok(())
    } else {
        Err("cannot mark remote cache complete".into())
    }
}

/// Called on the remote node after agents exit. Other agents retain their own shared locks.
pub fn prune(workdir: &Path) -> Result<(), String> {
    let root = workdir.join(ROOT);
    let entries = root.join("entries");
    let locks = root.join("locks");
    for path in [&root, &entries, &locks] {
        let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.file_type().is_dir() {
            return Err(format!("{} is not a directory", path.display()));
        }
    }
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&entries).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| valid_id(id)) else {
            continue;
        };
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let marker = entry.path().join(MARKER);
        let Ok(meta) = fs::symlink_metadata(&marker) else {
            continue;
        };
        let expected = format!("complete:{id}");
        if !meta.file_type().is_file()
            || fs::read_to_string(&marker)
                .ok()
                .as_deref()
                .map(str::trim_end)
                != Some(expected.as_str())
        {
            continue;
        }
        candidates.push((
            meta.modified().map_err(|e| e.to_string())?,
            id.to_owned(),
            entry.path(),
        ));
    }
    candidates.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut retained = 0;
    for (modified, id, path) in candidates {
        let lock_path = locks.join(format!("{id}.lock"));
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lock_path)
            .map_err(|e| format!("{}: {e}", lock_path.display()))?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                continue;
            }
            return Err(format!("locking {}: {error}", lock_path.display()));
        }
        let marker = path.join(MARKER);
        let Ok(meta) = fs::symlink_metadata(&marker) else {
            continue;
        };
        let expected = format!("complete:{id}");
        if !meta.file_type().is_file()
            || meta.modified().ok() != Some(modified)
            || fs::read_to_string(&marker)
                .ok()
                .as_deref()
                .map(str::trim_end)
                != Some(expected.as_str())
        {
            continue;
        }
        if retained < 2 {
            retained += 1;
        } else {
            // Host image caches hold read-only directories, which remove_dir_all cannot enter.
            make_removable(&path)
                .map_err(|e| format!("making {} removable: {e}", path.display()))?;
            fs::remove_dir_all(&path).map_err(|e| format!("removing {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Gives the owner access to every directory below `path`, never following symlinks.
fn make_removable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !fs::symlink_metadata(path)?.is_dir() {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(path)? {
        make_removable(&entry?.path())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn unavailable_copy_protection_fails_closed_with_a_named_diagnostic() {
        let root = Scratch(std::env::temp_dir().join(format!(
            "nestlet-remote-protect-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir_all(&root.0).unwrap();
        let node = Node {
            name: "r".into(),
            ssh: Some("host".into()),
            cpus: 2,
            memory_mb: 1536,
            runners: vec![crate::config::Runner::Go],
            env_file: String::new(),
            workdir: "/w".into(),
        };
        let id = "0".repeat(64);
        // flock missing or refusing on the node: the script never prints `shared`.
        let fake = |name: &str, body: &str| {
            let path = root.0.join(name);
            // A child writes it: a parallel test's fork would inherit this process's writable
            // descriptor, and running the script then fails with ETXTBSY.
            let written = std::process::Command::new("/bin/sh")
                .args(["-c", r#"printf '%s' "$1" > "$0""#])
                .arg(&path)
                .arg(format!("#!/bin/sh\n{body}\n"))
                .status()
                .unwrap();
            assert!(written.success());
            fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            path.to_string_lossy().into_owned()
        };
        for ssh in [fake("silent", "exit 1"), fake("wrong", "echo unavailable")] {
            let error = Guard::acquire_via(&ssh, &node, &id)
                .err()
                .expect("must fail");
            assert!(error.contains("remote cache protection failed"), "{error}");
        }
        let error = Guard::acquire_via(&root.0.join("missing").to_string_lossy(), &node, &id)
            .err()
            .expect("must fail");
        assert!(
            error.contains("starting remote cache protection"),
            "{error}"
        );
        assert!(Guard::acquire_via("ssh", &node, "short").is_err());
    }

    #[test]
    fn pruning_preserves_active_and_foreign_entries() {
        let root = Scratch(std::env::temp_dir().join(format!(
            "nestlet-remote-cache-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        let entries = root.0.join(ROOT).join("entries");
        let locks = root.0.join(ROOT).join("locks");
        fs::create_dir_all(&entries).unwrap();
        fs::create_dir_all(&locks).unwrap();
        let ids: Vec<_> = (0..5).map(|i| format!("{i:064x}")).collect();
        for id in &ids {
            let path = entries.join(id);
            fs::create_dir(&path).unwrap();
            fs::write(path.join(MARKER), format!("complete:{id}\n")).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        // A host image cache leaves read-only directories behind.
        let readonly = entries.join(&ids[1]).join("cache");
        fs::create_dir(&readonly).unwrap();
        fs::write(readonly.join("disk"), "x").unwrap();
        fs::set_permissions(
            &readonly,
            std::os::unix::fs::PermissionsExt::from_mode(0o500),
        )
        .unwrap();
        let active = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(locks.join(format!("{}.lock", ids[0])))
            .unwrap();
        assert_eq!(unsafe { libc::flock(active.as_raw_fd(), libc::LOCK_SH) }, 0);
        let foreign = entries.join("f".repeat(64));
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join("important"), "keep").unwrap();
        let external = root.0.join("external");
        fs::create_dir(&external).unwrap();
        symlink(&external, entries.join("e".repeat(64))).unwrap();

        prune(&root.0).unwrap();
        assert!(entries.join(&ids[0]).exists());
        assert!(!entries.join(&ids[1]).exists());
        assert!(!entries.join(&ids[2]).exists());
        assert!(entries.join(&ids[3]).exists());
        assert!(entries.join(&ids[4]).exists());
        assert!(foreign.join("important").exists());
        assert!(external.is_dir());

        // Closing is not enough: a child that a parallel test is spawning inherits the lock.
        assert_eq!(unsafe { libc::flock(active.as_raw_fd(), libc::LOCK_UN) }, 0);
        prune(&root.0).unwrap();
        assert!(!entries.join(&ids[0]).exists());
        assert!(foreign.join("important").exists());
    }
}
