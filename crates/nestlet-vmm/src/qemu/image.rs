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
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
) -> Result<(), ImageError> {
    #[cfg(target_os = "linux")]
    if let Some(owner) = owner.filter(|owner| owner.mapped_descriptor().is_some()) {
        return create_owned_overlay(qemu_img, base, overlay, timeout, owner);
    }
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
        owner,
        Tool::QemuImg,
        command,
        qemu_img,
        "run qemu-img",
        overlay,
        tool::RunOptions {
            timeout,
            inherit: &[],
        },
    )
}

#[cfg(target_os = "linux")]
fn create_owned_overlay(
    tool_path: &Path,
    base: &Path,
    output: PathBuf,
    timeout: Duration,
    owner: &std::sync::Arc<crate::ProcessOwner>,
) -> Result<(), ImageError> {
    use std::os::fd::AsRawFd;

    let (source, target) = owner.mapped_descriptor().expect("mapped owner");
    let root = PathBuf::from(format!("/proc/{}/fd/{source}", std::process::id()));
    // The base may be the disk of a running machine that is being captured. The new machine
    // checks its disk before it starts.
    let chain = confined::pin_chain(tool_path, base, &root, timeout, Some(owner), false, false)?;
    if chain.nodes.len() == confined::MAX_CHAIN_DEPTH {
        return Err(tool::failure(
            "create overlay",
            output,
            std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "the disk already has the most layers a machine can start with",
            ),
        ));
    }
    if chain.virtual_size == 0 {
        return Err(tool::failure(
            "create overlay",
            output,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "backing image has invalid virtual size",
            ),
        ));
    }
    let base_alias = owner
        .storage_child_path(base)
        .map_err(|error| tool::failure("resolve backing file", base.to_owned(), error))?;
    let created = owner
        .create_storage_file(&output)
        .map_err(|error| tool::failure("create overlay", output.clone(), error))?;
    let duplicate = if created.file.as_raw_fd() == target {
        Some(
            created
                .file
                .try_clone()
                .map_err(|error| tool::failure("duplicate overlay", output.clone(), error))?,
        )
    } else {
        None
    };
    let fd = duplicate.as_ref().unwrap_or(&created.file).as_raw_fd();
    let mut command = Command::new(tool_path);
    // The full backing chain is already checked through pinned descriptors. -u avoids
    // opening its path again while preserving the stable child-local name in the header.
    command
        .args(["create", "-u", "-f", "qcow2", "-F", "qcow2", "-b"])
        .arg(base_alias)
        .arg(format!("/proc/self/fd/{fd}"))
        .arg(chain.virtual_size.to_string());
    tool::run(
        Some(owner),
        Tool::QemuImg,
        command,
        tool_path,
        "run qemu-img",
        output,
        tool::RunOptions {
            timeout,
            inherit: &[fd],
        },
    )?;
    created.commit();
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) mod confined;

#[cfg(target_os = "linux")]
pub(crate) use confined::verify_chain;

#[cfg(not(target_os = "linux"))]
const MAX_CHAIN_DEPTH: usize = 16;

/// Inspect `disk` with `qemu-img info --backing-chain` and apply the system disk rules.
#[cfg(not(target_os = "linux"))]
pub(crate) fn verify_chain(
    qemu_img: &Path,
    disk: &Path,
    root: &Path,
    timeout: Duration,
    _owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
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
        crate::sys::canonicalize(root).map_err(|error| fail("resolve system disk root", error))?;
    let disk =
        crate::sys::canonicalize(disk).map_err(|error| fail("resolve system disk", error))?;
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
#[cfg(not(target_os = "linux"))]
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
    let mut command = Command::new(qemu_img);
    command
        .args(args)
        .arg(disk)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = crate::spawner::spawn(command).map_err(|error| fail("run qemu-img", error))?;
    let mut stdout = child.take_stdout().unwrap();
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
        let left = timeout.saturating_sub(started.elapsed());
        match child.wait_timeout(left.min(Duration::from_millis(10))) {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {}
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
#[cfg(not(target_os = "linux"))]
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
            // `C:\disk` is local; like QEMU, a single letter is never a protocol on Windows.
            let path = match backing.split_once(':') {
                Some((drive, path)) if cfg!(windows) && drive.len() == 1 => path,
                _ => backing,
            };
            if path.contains(':') {
                return Err(format!(
                    "{name} has a non-local backing reference {backing:?}"
                ));
            }
            let resolved = crate::sys::canonicalize(backing)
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
    owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
) -> Result<(), ImageError> {
    #[cfg(target_os = "linux")]
    if let Some(owner) = owner.filter(|owner| owner.mapped_descriptor().is_some()) {
        return convert_owned_overlay(qemu_img, overlay, output, timeout, owner);
    }
    let mut command = Command::new(qemu_img);
    command
        .args(["convert", "-f", "qcow2", "-O", "qcow2"])
        .arg(overlay)
        .arg(&output);
    tool::run(
        owner,
        Tool::QemuImg,
        command,
        qemu_img,
        "run qemu-img convert",
        output,
        tool::RunOptions {
            timeout,
            inherit: &[],
        },
    )
    .map_err(|error| ImageError {
        stage: "convert workspace disk",
        ..error
    })
}

#[cfg(target_os = "linux")]
fn convert_owned_overlay(
    tool_path: &Path,
    overlay: &Path,
    output: PathBuf,
    timeout: Duration,
    owner: &std::sync::Arc<crate::ProcessOwner>,
) -> Result<(), ImageError> {
    use std::os::fd::AsRawFd;

    let (source, target) = owner.mapped_descriptor().expect("mapped owner");
    let root = PathBuf::from(format!("/proc/{}/fd/{source}", std::process::id()));
    let mut chain =
        confined::pin_chain(tool_path, overlay, &root, timeout, Some(owner), false, true)?;
    let created = owner
        .create_storage_file(&output)
        .map_err(|error| tool::failure("create converted disk", output.clone(), error))?;
    let duplicate =
        if created.file.as_raw_fd() == target {
            Some(created.file.try_clone().map_err(|error| {
                tool::failure("duplicate converted disk", output.clone(), error)
            })?)
        } else {
            None
        };
    for (path, file) in &mut chain.nodes {
        if file.as_raw_fd() == target {
            *file = file
                .try_clone()
                .map_err(|error| tool::failure("duplicate backing file", path.clone(), error))?;
        }
    }
    let output_fd = duplicate.as_ref().unwrap_or(&created.file).as_raw_fd();
    let mut inherit = Vec::with_capacity(chain.nodes.len() + 1);
    let mut backing = serde_json::Value::Null;
    for (_, file) in chain.nodes.iter().rev() {
        let fd = file.as_raw_fd();
        inherit.push(fd);
        backing = serde_json::json!({
            "driver": "qcow2",
            "file": { "driver": "file", "filename": format!("/proc/self/fd/{fd}") },
            "backing": backing,
        });
    }
    inherit.push(output_fd);
    let mut command = Command::new(tool_path);
    command
        .args(["convert", "-f", "qcow2", "-O", "qcow2"])
        .arg(format!("json:{backing}"))
        .arg(format!("/proc/self/fd/{output_fd}"));
    tool::run(
        Some(owner),
        Tool::QemuImg,
        command,
        tool_path,
        "run qemu-img convert",
        output,
        tool::RunOptions {
            timeout,
            inherit: &inherit,
        },
    )?;
    created.commit();
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_os = "linux"))]
    use super::check_chain;
    use std::path::Path;

    #[cfg(not(target_os = "linux"))]
    fn check(json: &str) -> Result<(), String> {
        check_chain(json.as_bytes(), Path::new("/"))
    }

    /// Check an image whose backing file is this test's program.
    #[cfg(not(target_os = "linux"))]
    fn check_backing(root: &Path) -> Result<(), String> {
        let backing = std::env::current_exe().unwrap();
        let json = serde_json::json!([
            {"filename": "/c", "format": "qcow2", "full-backing-filename": &backing},
            {"filename": &backing, "format": "qcow2"},
        ]);
        check_chain(
            json.to_string().as_bytes(),
            &crate::sys::canonicalize(root).unwrap(),
        )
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
        create_overlay(tool, &base, child.clone(), t, None).unwrap();
        assert_eq!(
            verify_chain(tool, &child, &root, t, None).unwrap(),
            crate::sys::canonicalize(&child).unwrap()
        );
        // A chain whose parent lives outside the root is refused.
        let foreign = outside.join("base.qcow2");
        std::fs::rename(&base, &foreign).unwrap();
        let moved = root.join("moved.qcow2");
        create_overlay(tool, &foreign, moved.clone(), t, None).unwrap();
        assert!(
            verify_chain(tool, &moved, &root, t, None)
                .unwrap_err()
                .source
                .to_string()
                .contains("outside")
        );
        // A missing parent is refused.
        assert!(verify_chain(tool, &child, &root, t, None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn qemu_img_owner_helper() {
        let Some(dir) = std::env::var_os("NESTLET_IMAGE_OWNER_TEST") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let tool = dir.join("qemu-img");
        let base = dir.join("base.qcow2");
        let timeout = std::time::Duration::from_secs(60);
        match std::env::var("NESTLET_IMAGE_OWNER_MODE").unwrap().as_str() {
            "create" => {
                let _ = super::create_overlay(&tool, &base, dir.join("overlay"), timeout, None);
            }
            "inspect" => {
                let _ = super::verify_chain(&tool, &base, &dir, timeout, None);
            }
            _ => panic!("unknown test mode"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn qemu_img_dies_when_its_owner_is_killed() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("nestlet-image-owner-{}-{id}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let tool = dir.join("qemu-img");
        std::fs::write(
            &tool,
            "#!/bin/sh\nprintf '%s' $$ > \"$NESTLET_IMAGE_OWNER_TEST/pid\"\nexec /bin/sleep 300\n",
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut header = [0u8; 104];
        header[..4].copy_from_slice(b"QFI\xfb");
        header[4..8].copy_from_slice(&3u32.to_be_bytes());
        std::fs::write(dir.join("base.qcow2"), header).unwrap();
        for mode in ["create", "inspect"] {
            let pid_file = dir.join("pid");
            let mut owner = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "qemu::image::tests::qemu_img_owner_helper"])
                .env("NESTLET_IMAGE_OWNER_TEST", &dir)
                .env("NESTLET_IMAGE_OWNER_MODE", mode)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let start = Instant::now();
            let child = loop {
                if let Some(pid) = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    break pid;
                }
                if start.elapsed() >= Duration::from_secs(10) {
                    let _ = owner.kill();
                    let _ = owner.wait();
                    panic!("{mode}: qemu-img did not start");
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            owner.kill().unwrap();
            owner.wait().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let alive = || {
                std::fs::read_to_string(format!("/proc/{child}/stat")).is_ok_and(|stat| {
                    !stat
                        .rsplit(')')
                        .next()
                        .unwrap_or("")
                        .trim_start()
                        .starts_with('Z')
                })
            };
            while alive() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if alive() {
                unsafe { libc::kill(child as libc::pid_t, libc::SIGKILL) };
                panic!("{mode}: qemu-img survived its owner");
            }
            std::fs::remove_file(pid_file).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn accepts_a_local_qcow2_chain() {
        let program = std::env::current_exe().unwrap();
        assert_eq!(check_backing(program.parent().unwrap()), Ok(()));
    }

    #[cfg(not(target_os = "linux"))]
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
        assert!(
            check_backing(&std::env::temp_dir())
                .unwrap_err()
                .contains("outside")
        );
    }
}
