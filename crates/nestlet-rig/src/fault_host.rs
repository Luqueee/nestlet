//! The second `nestlet-host` of a run: built with `--features fault-injection`, for the scenarios
//! that declare the fixture `fault_host`. The default host stays the one every other scenario uses.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Whether a real run of the scenarios matching `only` includes fault scenarios.
pub fn needed(ids: &[String], only: &str) -> bool {
    ids.iter()
        .any(|id| id.starts_with("faults.") && id.contains(only))
}

/// The fault host: `NESTLET_FAULT_HOST_BIN` of this process, else a release build made now in its
/// own target directory (the same output path as the default host's would replace it).
pub fn ensure(repo: &Path) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("NESTLET_FAULT_HOST_BIN") {
        return Ok(PathBuf::from(path));
    }
    let target = repo.join("target/fault-injection");
    super::cli::build(
        "cargo build --release --features fault-injection (nestlet-host)",
        Command::new("cargo")
            .args([
                "build",
                "--locked",
                "--offline",
                "--release",
                "-p",
                "nestlet-runtime",
                "--features",
                "fault-injection",
                "--bin",
                "nestlet-host",
                "--target-dir",
            ])
            .arg(&target)
            .current_dir(repo),
    )?;
    Ok(target.join("release/nestlet-host"))
}

/// A private copy of the fault host this run built; one named by `NESTLET_FAULT_HOST_BIN` is used as is.
pub fn snapshot(host: PathBuf, dir: &Path) -> Result<PathBuf, String> {
    if std::env::var_os("NESTLET_FAULT_HOST_BIN").is_some() {
        return Ok(host);
    }
    let copy = dir.join("nestlet-host-fault");
    std::fs::copy(&host, &copy).map_err(|e| format!("copying {}: {e}", host.display()))?;
    Ok(copy)
}

/// The default host must refuse a configuration holding `system.faults` before it serves: the
/// guard against shipping the fault build as the default one. `lab` is a lab's `NESTLET_*` variables.
pub fn check_default_refuses(host: &Path, lab: &[(String, String)]) -> Result<(), String> {
    let var = |name: &str| {
        lab.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .ok_or_else(|| format!("the lab does not export {name}"))
    };
    let dir = std::env::temp_dir().join(format!("nestlet-rig-faults-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = (|| {
        let socket = dir.join("host.sock");
        let config = serde_json::json!({
            "socket": socket,
            "assets": {
                "kernel": var("NESTLET_KERNEL")?,
                "initramfs": var("NESTLET_INITRAMFS")?,
                "boot_image": var("NESTLET_BOOT_IMAGE")?,
                "blank_disk": var("NESTLET_BLANK_DISK")?,
                "cache_dir": var("NESTLET_CACHE_DIR")?,
            },
            "backend": {"kind": "qemu"},
            "images": {"image": var("NESTLET_IMAGE_DIR")?},
            "system": {
                "store": var("NESTLET_SYSTEM_DISK_STORE")?,
                "firmware": {"code": var("NESTLET_OVMF_CODE")?, "vars_template": var("NESTLET_OVMF_VARS")?},
                "max_machines": 1,
                "faults": {"shutdown_timeout_ms": 1500},
            },
            "lease_ms": 3000,
            "max_records": 128,
            "max_active": 16,
        });
        let file = dir.join("host.json");
        std::fs::write(&file, config.to_string()).map_err(|e| e.to_string())?;
        let mut child = Command::new(host)
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", host.display()))?;
        let stderr = child.stderr.take().expect("piped");
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut { stderr }, &mut text);
            text
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break Some(status);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let text = reader.join().unwrap_or_default();
        match status {
            Some(status)
                if !status.success()
                    && !socket.exists()
                    && text.contains("fault injection is not compiled") =>
            {
                Ok(())
            }
            Some(status) => Err(format!(
                "the default nestlet-host did not refuse a configuration with system.faults ({status}): {}",
                text.trim()
            )),
            None => {
                Err("the default nestlet-host kept running with system.faults configured".into())
            }
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}
