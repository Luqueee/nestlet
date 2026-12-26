//! The completion scripts, run by the real shells. Bash is required; Zsh and Fish run when installed.
#![cfg(target_os = "linux")]

use std::{
    fs,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const CLI: &str = env!("CARGO_BIN_EXE_nestlet");

/// What `shell` offers for the last of `words`, with `dir` first on `PATH`.
fn complete(shell: &str, dir: &Path, words: &[&str]) -> Option<Vec<String>> {
    let script = dir.join(shell);
    let output = Command::new(CLI)
        .args(["completion", shell])
        .output()
        .unwrap();
    fs::write(&script, output.stdout).unwrap();
    let script = script.display();
    let mut command = Command::new(shell);
    match shell {
        "bash" => command.args(["--norc", "-c"]).arg(format!(
            "source {script}; COMP_WORDS=(\"$@\"); COMP_CWORD=$(($# - 1)); _nestlet_complete; printf '%s\\n' \"${{COMPREPLY[@]}}\""
        )),
        "zsh" => command.args(["-f", "-c"]).arg(format!(
            "compdef() {{ : }}; compadd() {{ shift; print -l -- $@ }}; source {script}; words=(\"$@\"); CURRENT=$#; _nestlet_complete"
        )),
        _ => command.args(["--no-config", "-c"]).arg(format!(
            "source {script}; complete -C \"$argv\""
        )),
    };
    if shell != "fish" {
        command.arg(shell);
    }
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let output = match command.args(words).env("PATH", path).output() {
        Ok(output) => output,
        Err(_) if shell != "bash" => return None,
        Err(error) => panic!("{shell}: {error}"),
    };
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.is_empty(), "{shell} {words:?}: {error}");
    let mut offered: Vec<_> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    offered.sort();
    Some(offered)
}

/// A `nestlet` that offers its own arguments, so a test reads which question the shell asked.
fn stub(dir: &Path, body: &str) {
    let path = dir.join("nestlet");
    // Written by a child: a script this process holds open for writing cannot be executed.
    let status = Command::new("sh")
        .args([
            "-c",
            "printf '%s\\n' '#!/bin/sh' \"$1\" > \"$2\"",
            "sh",
            body,
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn every_shell_asks_the_right_host_where_a_command_takes_a_machine() {
    let dir = tempfile::tempdir().unwrap();
    stub(dir.path(), "IFS=_; echo \"$*\"");
    for shell in ["bash", "zsh", "fish"] {
        for (words, expected) in [
            (&["nestlet", "exec", ""][..], "completion_machines_running"),
            (
                &["nestlet", "exec", "-it", ""],
                "completion_machines_running",
            ),
            (&["nestlet", "stop", ""], "completion_machines_running"),
            (&["nestlet", "start", ""], "completion_machines_stopped"),
            (&["nestlet", "rm", "-f", ""], "completion_machines"),
            (&["nestlet", "snapshot", ""], "completion_machines"),
            (&["nestlet", "fork", ""], "completion_machines"),
            (
                &["nestlet", "fork", "--name", "x", ""],
                "completion_machines",
            ),
            (
                &["nestlet", "--host", "/s", "exec", ""],
                "--host_/s_completion_machines_running",
            ),
        ] {
            let Some(offered) = complete(shell, dir.path(), words) else {
                eprintln!("{shell} is not installed");
                break;
            };
            assert_eq!(offered, [expected], "{shell} {words:?}");
        }
    }
    // Bash splits `--host=/s` into three words.
    let words = ["nestlet", "--host", "=", "/s", "rm", ""];
    assert_eq!(
        complete("bash", dir.path(), &words).unwrap(),
        ["--host_/s_completion_machines"]
    );
    for shell in ["zsh", "fish"] {
        let words = ["nestlet", "--host=/s", "rm", ""];
        if let Some(offered) = complete(shell, dir.path(), &words) {
            assert_eq!(offered, ["--host=/s_completion_machines"], "{shell}");
        }
    }
}

#[test]
fn the_host_is_not_asked_elsewhere_and_no_answer_leaves_the_options() {
    let dir = tempfile::tempdir().unwrap();
    let asked = dir.path().join("asked");
    stub(dir.path(), &format!("echo x >> {}", asked.display()));
    for shell in ["bash", "zsh", "fish"] {
        for (words, expected) in [
            (&["nestlet", "exec", "web", ""][..], &[][..]),
            (&["nestlet", "exec", "web", "ls", ""], &[]),
            (&["nestlet", "rm", "-"], &["--help", "-f"]),
            (&["nestlet", "stop", "web", ""], &["--help"]),
            (&["nestlet", "fork", "web", "--name", ""], &[]),
            (&["nestlet", "update", "--channel", ""], &["dev", "stable"]),
        ] {
            if let Some(offered) = complete(shell, dir.path(), words) {
                assert_eq!(offered, expected, "{shell} {words:?}");
            }
        }
        assert!(!asked.exists(), "{shell} asked the host");
        if let Some(offered) = complete(shell, dir.path(), &["nestlet", "rm", ""]) {
            assert_eq!(offered, ["--help", "-f"], "{shell}");
            fs::remove_file(&asked).unwrap();
        }
    }
}

#[test]
fn cp_offers_machines_with_a_colon_and_local_files() {
    let dir = tempfile::tempdir().unwrap();
    stub(dir.path(), "echo web");
    let local = dir.path().join("web-report");
    fs::write(&local, "").unwrap();
    let local = local.display().to_string();
    let prefix = format!("{}/web-", dir.path().display());
    // Bash: the other shells hand files to their own completion functions.
    let offered = |words: &[&str]| complete("bash", dir.path(), words).unwrap();
    assert_eq!(offered(&["nestlet", "cp", "we"]), ["web:"]);
    assert_eq!(offered(&["nestlet", "cp", &prefix]), [local]);
    assert!(offered(&["nestlet", "cp", "web", ":", "/a"]).is_empty());
    assert!(offered(&["nestlet", "cp", "--exclude", ""]).is_empty());
}

#[test]
fn a_host_that_does_not_answer_gives_nothing_within_a_second() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let socket = dir.path().join("host.sock");
    let machines = || {
        let started = Instant::now();
        let output = Command::new(CLI)
            .arg("--host")
            .arg(&socket)
            .args(["completion", "machines", "running"])
            .output()
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(output.status.success());
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{output:?}"
        );
    };
    machines();
    let _silent = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    machines();
}
