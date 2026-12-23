//! Exercise daemon commands with isolated systemd and journal stubs.
#![cfg(target_os = "linux")]

use std::{
    fs,
    io::{BufRead, BufReader, Read},
    os::{fd::FromRawFd, unix::fs::PermissionsExt},
    path::PathBuf,
    process::{Command, Output, Stdio},
};

struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let rig = Self { root };
        fs::create_dir(rig.path("bin")).unwrap();
        rig.script(
            "systemctl",
            r#"
echo "$*" >> "$CALLS"
[ "$1" = --user ] && shift
if [ "$1" = show ]; then
    [ "$FAIL" = show ] && { echo 'manager unavailable' >&2; exit 1; }
    if [ "$2" = --property=LoadState ]; then
        echo "${LOAD_STATE:-loaded}"
    elif [ "$4" = nestletd.socket ]; then
        echo "${SOCKET_STATE:-inactive}"
    else
        echo "${SERVICE_STATE:-inactive}"
    fi
else
    [ "$FAIL" = "$1 $2" ] && { echo 'permission denied' >&2; exit 1; }
fi
exit 0
"#,
        );
        rig.script(
            "journalctl",
            r#"
echo "$*" >> "$JOURNAL_CALLS"
[ "$FAIL_JOURNAL" = yes ] && { echo 'journal access denied' >&2; exit 1; }
echo 'host log entry'
case " $* " in *' --follow '*) read ignored || :;; esac
"#,
        );
        rig
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn script(&self, name: &str, body: &str) {
        let path = self.path("bin").join(name);
        // A child writes it: a parallel test's fork would inherit this process's writable
        // descriptor, and running the script then fails with ETXTBSY.
        let written = Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$1" > "$0""#])
            .arg(&path)
            .arg(format!("#!/bin/sh\n{body}\n"))
            .status()
            .unwrap();
        assert!(written.success());
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nestlet"));
        command
            .args(["daemon"])
            .args(args)
            .env_clear()
            .env("PATH", self.path("bin"))
            .env("HOME", self.root.path())
            .env("NO_COLOR", "1")
            .env("CALLS", self.path("systemctl.log"))
            .env("JOURNAL_CALLS", self.path("journalctl.log"));
        command
    }

    fn calls(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap_or_default()
    }
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

#[test]
fn help_keeps_all_words_at_normal_and_narrow_widths_without_color() {
    for args in [&[][..], &["daemon", "install", "--help"][..]] {
        let output = |width: &str| {
            let result = Command::new(env!("CARGO_BIN_EXE_nestlet"))
                .args(args)
                .env("COLUMNS", width)
                .env("NO_COLOR", "1")
                .output()
                .unwrap();
            assert!(result.status.success());
            assert!(!result.stdout.contains(&0x1b));
            String::from_utf8(result.stdout).unwrap()
        };
        let normal = output("80");
        let narrow = output("24");
        assert_eq!(
            normal.split_whitespace().collect::<Vec<_>>(),
            narrow.split_whitespace().collect::<Vec<_>>()
        );
        if args.is_empty() {
            assert!(normal.contains("  daemon      Install"));
        } else {
            for option in ["--user", "--assets", "--no-units", "--linger"] {
                assert!(narrow.contains(option), "{option}");
            }
        }
    }
}

#[test]
fn version_and_invalid_arguments_do_not_need_a_host() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_nestlet"))
            .args(args)
            .env_clear()
            .env("NESTLET_HOST", "/nonexistent/nestlet.sock")
            .output()
            .unwrap()
    };

    for args in [
        &["--version"][..],
        &["--host", "/nonexistent/nestlet.sock", "--version"][..],
    ] {
        let output = run(args);
        assert!(output.status.success());
        assert_eq!(
            text(&output.stdout),
            format!("nestlet {}\n", env!("CARGO_PKG_VERSION"))
        );
        assert!(output.stderr.is_empty());
    }
    for args in [&["--version", "extra"][..], &["unknown-command"][..]] {
        let output = run(args);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(text(&output.stderr).contains("nestlet --help"));
        assert!(!text(&output.stderr).contains("setup"));
    }
    for args in [&["--help"][..], &["completion", "bash"][..]] {
        let output = run(args);
        assert!(output.status.success());
        assert!(text(&output.stdout).contains("--version"));
    }
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        text(&output.stdout),
        text(&output.stderr)
    );
}

#[test]
fn status_reports_states_scopes_and_verbose_details() {
    for (socket, service, state) in [
        ("active", "inactive", "READY"),
        ("active", "active", "RUNNING"),
        ("inactive", "inactive", "STOPPED"),
    ] {
        for (flag, scope, prefix) in [(None, "System", ""), (Some("--user"), "User", "--user ")] {
            let rig = Rig::new();
            let mut args = vec!["status", "--verbose"];
            if let Some(flag) = flag {
                args.push(flag);
            }
            let output = rig
                .command(&args)
                .env("SOCKET_STATE", socket)
                .env("SERVICE_STATE", service)
                .output()
                .unwrap();
            success(&output);
            let stdout = text(&output.stdout);
            assert!(stdout.contains(state) && stdout.contains(scope), "{stdout}");
            assert!(stdout.contains(&format!("SOCKET  {socket}")), "{stdout}");
            assert!(stdout.contains(&format!("SERVICE {service}")), "{stdout}");
            assert_eq!(
                rig.calls("systemctl.log"),
                format!(
                    "{prefix}show --property=LoadState --value nestletd.socket\n{prefix}show --property=ActiveState --value nestletd.socket\n{prefix}show --property=LoadState --value nestletd.service\n{prefix}show --property=ActiveState --value nestletd.service\n"
                )
            );
        }
    }
    let output = Rig::new().command(&["status"]).output().unwrap();
    success(&output);
    assert!(!text(&output.stdout).contains("SOCKET"));
    assert!(!text(&output.stdout).contains("SERVICE"));
}

#[test]
fn mixed_terminal_streams_color_only_the_terminal_and_respect_no_color() {
    for (action, terminal_stderr, no_color) in [
        ("status", false, false),
        ("stop", true, false),
        ("stop", true, true),
    ] {
        let rig = Rig::new();
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty initializes both descriptors, transferred to File below.
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            },
            0
        );
        // SAFETY: openpty returned distinct owned descriptors.
        let mut master = unsafe { fs::File::from_raw_fd(master) };
        // SAFETY: this is the other owned descriptor from openpty.
        let slave = unsafe { fs::File::from_raw_fd(slave) };
        let mut command = rig.command(&[action, "--user"]);
        command
            .env("SOCKET_STATE", "active")
            .env("SERVICE_STATE", "active");
        if !no_color {
            command.env_remove("NO_COLOR");
        }
        if terminal_stderr {
            command.stderr(Stdio::from(slave));
        } else {
            command.stdout(Stdio::from(slave));
        }
        let output = command.output().unwrap();
        drop(command);
        success(&output);
        let mut terminal = Vec::new();
        let _ = master.read_to_end(&mut terminal);
        let piped = if terminal_stderr {
            &output.stdout
        } else {
            &output.stderr
        };
        assert!(!piped.contains(&0x1b));
        if no_color {
            assert!(!terminal.contains(&0x1b));
        } else {
            assert!(terminal.contains(&0x1b));
        }
        assert!(text(&terminal).contains(if terminal_stderr {
            "Warning:"
        } else {
            "RUNNING"
        }));
    }
}

#[test]
fn status_rejects_failed_unknown_unloaded_and_inaccessible_units() {
    for (key, value, diagnostic) in [
        ("SOCKET_STATE", "failed", "nestletd.socket"),
        ("SERVICE_STATE", "activating", "nestletd.service"),
        ("LOAD_STATE", "not-found", "nestletd.socket"),
        ("FAIL", "show", "manager unavailable"),
    ] {
        let output = Rig::new()
            .command(&["status", "--user"])
            .env(key, value)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            text(&output.stderr).contains(diagnostic),
            "{}",
            text(&output.stderr)
        );
        for healthy in ["READY", "RUNNING", "STOPPED"] {
            assert!(!text(&output.stdout).contains(healthy));
        }
    }
}

#[test]
fn lifecycle_uses_selected_manager_and_socket_safe_order() {
    for (action, expected) in [
        ("start", "start nestletd.socket\n"),
        ("stop", "stop nestletd.socket\nstop nestletd.service\n"),
        (
            "restart",
            "stop nestletd.socket\nstop nestletd.service\nstart nestletd.socket\n",
        ),
    ] {
        for user in [false, true] {
            let rig = Rig::new();
            let mut args = vec![action];
            if user {
                args.push("--user");
            }
            let output = rig.command(&args).output().unwrap();
            success(&output);
            let calls = if user {
                expected
                    .lines()
                    .map(|line| format!("--user {line}\n"))
                    .collect::<String>()
            } else {
                expected.to_owned()
            };
            assert_eq!(rig.calls("systemctl.log"), calls);
            if action != "start" {
                let stderr = text(&output.stderr);
                assert!(
                    stderr.contains("interrupt") && stderr.contains("destroy"),
                    "{stderr}"
                );
            }
        }
    }
}

#[test]
fn lifecycle_failure_stops_at_failing_operation_without_success() {
    for (failure, calls) in [
        ("stop nestletd.socket", "--user stop nestletd.socket\n"),
        (
            "stop nestletd.service",
            "--user stop nestletd.socket\n--user stop nestletd.service\n",
        ),
        (
            "start nestletd.socket",
            "--user stop nestletd.socket\n--user stop nestletd.service\n--user start nestletd.socket\n",
        ),
    ] {
        let rig = Rig::new();
        let output = rig
            .command(&["restart", "--user"])
            .env("FAIL", failure)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(rig.calls("systemctl.log"), calls);
        assert!(text(&output.stderr).contains(failure));
        assert!(text(&output.stderr).contains("permission denied"));
        assert!(!text(&output.stdout).contains("restarted"));
    }
    let rig = Rig::new();
    fs::remove_file(rig.path("bin/systemctl")).unwrap();
    let output = rig.command(&["start"]).output().unwrap();
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("systemctl"));
}

#[test]
fn logs_forward_journal_output_and_scope() {
    for (args, expected) in [
        (&["logs"][..], "--no-pager -u nestletd.service\n"),
        (
            &["logs", "--user"][..],
            "--user --no-pager -u nestletd.service\n",
        ),
    ] {
        let rig = Rig::new();
        let output = rig.command(args).output().unwrap();
        success(&output);
        assert!(text(&output.stdout).contains("host log entry"));
        assert_eq!(rig.calls("journalctl.log"), expected);
        assert_eq!(rig.calls("systemctl.log"), "");
    }
}

#[test]
fn follow_streams_user_logs_until_input_closes() {
    let rig = Rig::new();
    let mut child = rig
        .command(&["logs", "--user", "--follow"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line, "host log entry\n");
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    success(&output);
    assert_eq!(
        rig.calls("journalctl.log"),
        "--user --no-pager -u nestletd.service --follow\n"
    );
}

#[test]
fn terminal_logs_use_neutral_badges_when_priority_is_missing() {
    let rig = Rig::new();
    rig.script(
        "journalctl",
        r#"printf '%s\n' '{"MESSAGE":"hello world"}' '{"PRIORITY":"4","SYSLOG_IDENTIFIER":"host","MESSAGE":"warning disk"}' '{"PRIORITY":"6","SYSLOG_IDENTIFIER":"host","MESSAGE":"started machine"}'"#,
    );
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty initializes both descriptors; ownership is transferred to File below.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        },
        0
    );
    let mut master = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    let output = rig
        .command(&["logs"])
        .env_remove("NO_COLOR")
        .stdout(Stdio::from(slave))
        .output()
        .unwrap();
    success(&output);
    let mut bytes = Vec::new();
    // A PTY reports EIO after its slave closes, including after all output was read.
    let _ = master.read_to_end(&mut bytes);
    let text = text(&bytes);
    assert!(
        text.contains("--:--:--") && text.contains("\x1b[97;100m -"),
        "{text:?}"
    );
    assert!(text.contains("\x1b[30;48;2;187;122;63m HOST"), "{text:?}");
    assert!(text.contains("WARNING warning disk"), "{text:?}");
    assert!(text.contains("\x1b[30;48;2;76;173;84m HOST"), "{text:?}");
    assert!(text.contains("hello") && text.contains("world"), "{text:?}");
}

#[test]
fn logs_fail_without_privilege_escalation_or_scope_fallback() {
    let rig = Rig::new();
    let output = rig
        .command(&["logs", "--user"])
        .env("FAIL_JOURNAL", "yes")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("journal"));
    assert_eq!(
        rig.calls("journalctl.log"),
        "--user --no-pager -u nestletd.service\n"
    );
    assert_eq!(rig.calls("systemctl.log"), "");

    fs::remove_file(rig.path("bin/journalctl")).unwrap();
    let output = rig.command(&["logs"]).output().unwrap();
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("journalctl"));
}
