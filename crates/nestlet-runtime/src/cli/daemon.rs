use std::{
    io::{self, BufRead, IsTerminal, Write},
    process::{Command, Stdio},
};

const SOCKET: &str = "nestletd.socket";
pub(super) const SERVICE: &str = "nestletd.service";

pub(super) fn systemctl(user: bool, args: &[&str]) -> io::Result<std::process::Output> {
    let mut command = Command::new("systemctl");
    if user {
        command.arg("--user");
    }
    let output = command
        .args(args)
        .output()
        .map_err(|e| io::Error::other(format!("cannot run systemctl: {e}")))?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "systemctl {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output)
}

/// Whether the host process runs, or is starting or stopping.
#[cfg(target_os = "linux")]
pub(super) fn active(user: bool) -> io::Result<bool> {
    let output = systemctl(
        user,
        &["show", "--property=ActiveState", "--value", SERVICE],
    )?;
    let state = String::from_utf8_lossy(&output.stdout);
    Ok(!matches!(state.trim(), "inactive" | "failed"))
}

fn state(user: bool, unit: &str) -> io::Result<String> {
    let loaded = systemctl(user, &["show", "--property=LoadState", "--value", unit])?;
    if String::from_utf8_lossy(&loaded.stdout).trim() != "loaded" {
        return Err(io::Error::other(format!("{unit}: unit is not loaded")));
    }
    let output = systemctl(user, &["show", "--property=ActiveState", "--value", unit])?;
    let state = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !matches!(state.as_str(), "active" | "inactive") {
        return Err(io::Error::other(format!(
            "{unit}: unexpected or failed state {state:?}"
        )));
    }
    Ok(state)
}

pub(super) fn run(action: &str, user: bool, verbose: bool, follow: bool) -> io::Result<u8> {
    match action {
        "status" => {
            let socket = state(user, SOCKET)?;
            let service = state(user, SERVICE)?;
            let status = if service == "active" {
                "RUNNING"
            } else if socket == "active" {
                "READY"
            } else {
                "STOPPED"
            };
            let color = if status == "STOPPED" {
                "38;2;187;122;63"
            } else {
                "32"
            };
            println!(
                "DAEMON  {}\nSCOPE   {}",
                super::style(status, color),
                if user { "User" } else { "System" }
            );
            if verbose {
                println!("SOCKET  {socket}\nSERVICE {service}");
            }
        }
        "start" => {
            systemctl(user, &["start", SOCKET])?;
            println!("Daemon socket started.");
        }
        "stop" | "restart" => {
            eprintln!(
                "{} stopping the daemon can interrupt or destroy running machines.",
                super::style_stderr("Warning:", "38;2;187;122;63")
            );
            systemctl(user, &["stop", SOCKET])?;
            systemctl(user, &["stop", SERVICE])?;
            if action == "restart" {
                systemctl(user, &["start", SOCKET])?;
            }
            println!(
                "Daemon {}.",
                if action == "restart" {
                    "restarted"
                } else {
                    "stopped"
                }
            );
        }
        "logs" => return logs(user, follow),
        _ => return Err(io::Error::other("unknown daemon action")),
    }
    Ok(0)
}

fn logs(user: bool, follow: bool) -> io::Result<u8> {
    let mut command = Command::new("journalctl");
    if user {
        command.arg("--user");
    }
    command.args(["--no-pager", "-u", SERVICE]);
    if follow {
        command.arg("--follow");
    }
    let styled = super::color_enabled(
        io::stdout().is_terminal(),
        std::env::var_os("NO_COLOR").is_some(),
    );
    if !styled {
        let status = command
            .status()
            .map_err(|e| io::Error::other(format!("cannot run journalctl: {e}")))?;
        return if status.success() {
            Ok(0)
        } else {
            Err(io::Error::other(format!("journalctl failed: {status}")))
        };
    }
    let mut child = command
        .arg("--output=json")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::other(format!("cannot run journalctl: {e}")))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("cannot read journal output"))?;
    let mut output = io::stdout().lock();
    for line in io::BufReader::new(stdout).lines() {
        let line = line?;
        let entry: serde_json::Value = serde_json::from_str(&line)
            .map_err(|e| io::Error::other(format!("invalid journal entry: {e}")))?;
        write_entry(&mut output, &entry)?;
        output.flush()?;
    }
    let status = child.wait()?;
    if status.success() {
        Ok(0)
    } else {
        Err(io::Error::other(format!("journalctl failed: {status}")))
    }
}

fn write_entry(output: &mut impl Write, entry: &serde_json::Value) -> io::Result<()> {
    let time = entry
        .get("__REALTIME_TIMESTAMP")
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse::<i64>().ok())
        .map(timestamp)
        .unwrap_or_else(|| "--:--:--".into());
    write!(output, "\x1b[90m{time}\x1b[0m ")?;
    let priority = entry
        .get("PRIORITY")
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse::<u8>().ok());
    let (color, severity) = match priority {
        Some(0..=3) => ("30;48;2;187;63;63", Some("ERROR")),
        Some(4) => ("30;48;2;187;122;63", Some("WARNING")),
        Some(5..=7) => ("30;48;2;76;173;84", None),
        _ => ("97;100", None),
    };
    let component = entry
        .get("SYSLOG_IDENTIFIER")
        .and_then(|v| v.as_str())
        .unwrap_or("-")
        .chars()
        .filter(|c| !c.is_control())
        .take(12)
        .collect::<String>()
        .to_uppercase();
    write!(output, "\x1b[{color}m {component:<12} \x1b[0m ")?;
    if let Some(severity) = severity {
        write!(output, "{severity} ")?;
    }
    if let Some(message) = entry.get("MESSAGE").and_then(|v| v.as_str()) {
        output.write_all(message.as_bytes())?;
    } else if let Some(bytes) = entry.get("MESSAGE").and_then(|v| v.as_array()) {
        for value in bytes {
            if let Some(byte) = value.as_u64().and_then(|v| u8::try_from(v).ok()) {
                output.write_all(&[byte])?;
            }
        }
    }
    writeln!(output)
}

fn timestamp(micros: i64) -> String {
    let seconds = (micros / 1_000_000) as libc::time_t;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: local points to writable tm storage and seconds remains alive for the call.
    if unsafe { libc::localtime_r(&seconds, local.as_mut_ptr()) }.is_null() {
        return "--:--:--".into();
    }
    // SAFETY: a non-null result means localtime_r initialized the storage.
    let local = unsafe { local.assume_init() };
    format!(
        "{:02}:{:02}:{:02}",
        local.tm_hour, local.tm_min, local.tm_sec
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_payload_is_untouched_and_severity_is_visible() {
        for (priority, color, label) in [
            ("3", "30;48;2;187;63;63", "ERROR "),
            ("4", "30;48;2;187;122;63", "WARNING "),
            ("6", "30;48;2;76;173;84", ""),
        ] {
            let entry = serde_json::json!({
                "SYSLOG_IDENTIFIER": "nestletd",
                "PRIORITY": priority,
                "MESSAGE": [0, 27, 255, 10, 65]
            });
            let mut output = Vec::new();
            write_entry(&mut output, &entry).unwrap();
            let mut expected =
                format!("\x1b[90m--:--:--\x1b[0m \x1b[{color}m NESTLETD     \x1b[0m {label}")
                    .into_bytes();
            expected.extend_from_slice(&[0, 27, 255, 10, 65, 10]);
            assert_eq!(output, expected);
        }

        let mut output = Vec::new();
        write_entry(
            &mut output,
            &serde_json::json!({"MESSAGE": "hello \u{1b}[0mworld"}),
        )
        .unwrap();
        assert_eq!(
            output,
            b"\x1b[90m--:--:--\x1b[0m \x1b[97;100m -            \x1b[0m hello \x1b[0mworld\n"
        );
    }
}
