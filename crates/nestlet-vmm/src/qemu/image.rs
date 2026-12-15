use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::ImageError;
use crate::tool::{self, Tool};

pub(crate) fn create_overlay(
    qemu_img: &Path,
    base: &Path,
    overlay: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let mut command = Command::new(qemu_img);
    command
        .arg("create")
        .arg("-f")
        .arg("qcow2")
        .arg("-F")
        .arg("qcow2")
        .arg("-b")
        .arg(base)
        .arg(&overlay);
    tool::run(
        Tool::QemuImg,
        command,
        qemu_img,
        "run qemu-img",
        overlay,
        timeout,
    )
}

const MAX_CHAIN_DEPTH: usize = 16;

/// Inspect `disk` with `qemu-img info --backing-chain` and apply the system disk rules.
pub(crate) fn verify_chain(
    qemu_img: &Path,
    disk: &Path,
    root: &Path,
    timeout: Duration,
) -> Result<PathBuf, ImageError> {
    let fail = |stage: &'static str, source: std::io::Error| ImageError {
        stage,
        path: disk.to_owned(),
        source,
        child: None,
        cleanup: None,
    };
    let invalid = |text: String| fail("verify system disk", std::io::Error::other(text));
    let root =
        std::fs::canonicalize(root).map_err(|error| fail("resolve system disk root", error))?;
    let disk = std::fs::canonicalize(disk).map_err(|error| fail("resolve system disk", error))?;
    if !disk.starts_with(&root) {
        return Err(invalid(format!(
            "{} is outside the authorized root {}",
            disk.display(),
            root.display()
        )));
    }
    let (ok, text) = capture(
        qemu_img,
        &["info", "--backing-chain", "--output=json", "-U"],
        &disk,
        timeout,
    )?;
    if !ok {
        return Err(invalid(
            "qemu-img could not read the disk or its backing chain (missing, cyclic or unreadable)"
                .into(),
        ));
    }
    check_chain(&text, &root).map_err(invalid)?;
    // Offline consistency of the image's own metadata; guest file systems are not checked.
    let (ok, _) = capture(qemu_img, &["check", "-U", "--output=json"], &disk, timeout)?;
    if !ok {
        return Err(invalid(
            "qemu-img check reported corruption or leaks".into(),
        ));
    }
    Ok(disk)
}

/// Run `qemu-img args... disk`, returning whether it succeeded and up to 1 MiB of stdout.
/// The process is killed and reaped on timeout.
fn capture(
    qemu_img: &Path,
    args: &[&str],
    disk: &Path,
    timeout: Duration,
) -> Result<(bool, Vec<u8>), ImageError> {
    let fail = |stage: &'static str, source: std::io::Error| ImageError {
        stage,
        path: disk.to_owned(),
        source,
        child: None,
        cleanup: None,
    };
    let mut child = Command::new(qemu_img)
        .args(args)
        .arg(disk)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| fail("run qemu-img", error))?;
    let mut stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut text = Vec::new();
        stdout
            .by_ref()
            .take(1 << 20)
            .read_to_end(&mut text)
            .map(|_| text)
    });
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail(
                    "run qemu-img",
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "qemu-img timed out"),
                ));
            }
            Err(error) => return Err(fail("wait for qemu-img", error)),
        }
    };
    let text = reader
        .join()
        .map_err(|_| fail("read qemu-img", std::io::Error::other("reader failed")))?
        .map_err(|error| fail("read qemu-img", error))?;
    Ok((status.success(), text))
}

/// Apply the structural rules to `qemu-img info --backing-chain --output=json` output.
fn check_chain(json: &[u8], root: &Path) -> Result<(), String> {
    let chain: serde_json::Value =
        serde_json::from_slice(json).map_err(|error| format!("unreadable chain: {error}"))?;
    let chain = chain
        .as_array()
        .filter(|chain| !chain.is_empty())
        .ok_or("empty chain")?;
    if chain.len() > MAX_CHAIN_DEPTH {
        return Err(format!(
            "backing chain has {} images; at most {MAX_CHAIN_DEPTH} are allowed",
            chain.len()
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for image in chain {
        let name = image["filename"].as_str().unwrap_or("?");
        if image["format"] != "qcow2" {
            return Err(format!("{name} is not qcow2"));
        }
        if !seen.insert(name.to_owned()) {
            return Err(format!("{name} appears twice in the chain"));
        }
        if image["format-specific"]["data"]["data-file"].is_string() {
            return Err(format!("{name} uses an external data file"));
        }
        if let Some(backing) = image["full-backing-filename"].as_str() {
            if backing.contains(':') {
                return Err(format!(
                    "{name} has a non-local backing reference {backing:?}"
                ));
            }
            let resolved = std::fs::canonicalize(backing)
                .map_err(|error| format!("backing file {backing:?} unavailable: {error}"))?;
            if !resolved.starts_with(root) {
                return Err(format!(
                    "backing file {backing:?} is outside the authorized root"
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn convert_overlay(
    qemu_img: &Path,
    overlay: &Path,
    output: PathBuf,
    timeout: Duration,
) -> Result<(), ImageError> {
    let mut command = Command::new(qemu_img);
    command
        .args(["convert", "-f", "qcow2", "-O", "qcow2"])
        .arg(overlay)
        .arg(&output);
    tool::run(
        Tool::QemuImg,
        command,
        qemu_img,
        "run qemu-img convert",
        output,
        timeout,
    )
    .map_err(|error| ImageError {
        stage: "convert workspace disk",
        ..error
    })
}

#[cfg(test)]
mod tests {
    use super::check_chain;
    use std::path::Path;

    fn check(json: &str) -> Result<(), String> {
        check_chain(json.as_bytes(), Path::new("/"))
    }

    /// Needs a real `qemu-img` on `PATH`; run with `--ignored`.
    #[test]
    #[ignore = "requires qemu-img"]
    fn real_qemu_img_enforces_the_authorized_root() {
        use super::{create_overlay, verify_chain};
        use std::process::Command;
        use std::time::Duration;
        let tool = Path::new("qemu-img");
        let t = Duration::from_secs(10);
        let dir = std::env::temp_dir().join(format!("nestlet-chain-{}", std::process::id()));
        let (root, outside) = (dir.join("root"), dir.join("outside"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let base = root.join("base.qcow2");
        assert!(
            Command::new(tool)
                .args(["create", "-f", "qcow2"])
                .arg(&base)
                .arg("1M")
                .status()
                .unwrap()
                .success()
        );
        let child = root.join("child.qcow2");
        create_overlay(tool, &base, child.clone(), t).unwrap();
        assert_eq!(
            verify_chain(tool, &child, &root, t).unwrap(),
            child.canonicalize().unwrap()
        );
        // A chain whose parent lives outside the root is refused.
        let foreign = outside.join("base.qcow2");
        std::fs::rename(&base, &foreign).unwrap();
        let moved = root.join("moved.qcow2");
        create_overlay(tool, &foreign, moved.clone(), t).unwrap();
        assert!(
            verify_chain(tool, &moved, &root, t)
                .unwrap_err()
                .source
                .to_string()
                .contains("outside")
        );
        // A missing parent is refused.
        assert!(verify_chain(tool, &child, &root, t).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn accepts_a_local_qcow2_chain() {
        let json = r#"[{"filename":"/c","format":"qcow2","full-backing-filename":"/"},
                       {"filename":"/","format":"qcow2"}]"#;
        assert_eq!(check(json), Ok(()));
    }

    #[test]
    fn rejects_unsafe_chains() {
        for (json, text) in [
            (r#"[{"filename":"/a","format":"raw"}]"#, "not qcow2"),
            (
                r#"[{"filename":"/a","format":"qcow2","format-specific":{"data":{"data-file":"/x"}}}]"#,
                "external data file",
            ),
            (
                r#"[{"filename":"/a","format":"qcow2","full-backing-filename":"nbd://h/x"}]"#,
                "non-local backing",
            ),
            (
                r#"[{"filename":"/a","format":"qcow2"},{"filename":"/a","format":"qcow2"}]"#,
                "twice",
            ),
            ("[]", "empty"),
        ] {
            assert!(check(json).unwrap_err().contains(text), "{json}");
        }
        let deep = format!(
            "[{}]",
            (0..17)
                .map(|n| format!(r#"{{"filename":"/{n}","format":"qcow2"}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(check(&deep).unwrap_err().contains("at most 16"));
        let outside =
            r#"[{"filename":"/a","format":"qcow2","full-backing-filename":"/etc/hostname"}]"#;
        assert!(
            check_chain(outside.as_bytes(), Path::new("/data/projects"))
                .unwrap_err()
                .contains("outside")
        );
    }
}
