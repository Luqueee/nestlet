//! Socket activation end to end: a pre-bound listener handed down as descriptor 3 with
//! `LISTEN_PID`/`LISTEN_FDS`, the way systemd starts `nestlet.service`, and the CLI reaching it.

use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixListener, process::CommandExt},
    },
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

/// A host configuration that starts without QEMU: stand-in tools, empty firmware, an install
/// laid out under `data`. It names no `socket`: an activated host must not need one.
fn stand_in_host(root: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let guest = nestlet_runtime::install::guest_dir(&root.join("data"));
    fs::create_dir_all(&guest).unwrap();
    for name in nestlet_runtime::install::GUEST_FILES {
        fs::write(guest.join(name), b"").unwrap();
    }
    for name in ["code.fd", "vars.fd"] {
        fs::write(root.join(name), b"").unwrap();
    }
    let config = root.join("host.json");
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "backend": { "kind": "qemu", "qemu": "/bin/true", "qemu_img": "/bin/true" },
            "mkfs_ext4": "/bin/true",
            "store": root.join("store"),
            "cache_dir": root.join("cache"),
            "firmware": { "code": root.join("code.fd"), "vars_template": root.join("vars.fd") },
        }))
        .unwrap(),
    )
    .unwrap();
    (config, root.join("data"))
}

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Bind `socket` (mode 0600) the way the socket unit does.
fn listen(socket: &std::path::Path) -> UnixListener {
    let listener = UnixListener::bind(socket).unwrap();
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener
}

/// Start `nestlet-host CONFIG` with `listener` as descriptor 3, as systemd would.
fn activate(
    listener: &UnixListener,
    config: &std::path::Path,
    data: &std::path::Path,
    dir: &std::path::Path,
) -> std::process::Child {
    let fd = listener.as_raw_fd();
    let mut command = Command::new("sh");
    // `$$` is the shell's PID and `exec` keeps it, so LISTEN_PID names the host.
    command
        .args(["-c", r#"LISTEN_PID=$$ LISTEN_FDS=1 exec "$0" "$1""#])
        .arg(env!("CARGO_BIN_EXE_nestlet-host"))
        .arg(config)
        .env("XDG_DATA_HOME", data)
        .env("XDG_RUNTIME_DIR", dir.join("no-runtime"))
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: only dup2 between the fork and the exec.
    unsafe {
        command.pre_exec(move || {
            // `fd` may already be 3, where dup2 does nothing and close-on-exec would stay set.
            if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn().unwrap()
}

fn stand_in_dirs(dir: &std::path::Path) {
    for name in ["store", "cache"] {
        fs::create_dir(dir.join(name)).unwrap();
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn the_host_serves_a_socket_passed_as_descriptor_three() {
    let dir = private_dir();
    stand_in_dirs(dir.path());
    let (config, data) = stand_in_host(dir.path());
    let socket = dir.path().join("host.sock");
    let listener = listen(&socket);
    let host = Kill(activate(&listener, &config, &data, dir.path()));

    // The listener existed before the host did: the connection queues until the host serves.
    let deadline = Instant::now() + Duration::from_secs(20);
    let output = loop {
        let output = Command::new(env!("CARGO_BIN_EXE_nestlet"))
            .arg("--host")
            .arg(&socket)
            .arg("ps")
            .output()
            .unwrap();
        if output.status.success() || Instant::now() > deadline {
            break output;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"MACHINE ID\tNAME\tIMAGE\tSTATE\n");
    assert!(
        !dir.path().join("no-runtime").exists(),
        "no socket was bound of its own"
    );
    drop(host);
}

/// An activated host that cannot start has no terminal: the CLI that woke it shows the cause,
/// and the next start that succeeds clears it.
#[test]
fn the_cli_shows_why_an_activated_host_died() {
    let dir = private_dir();
    stand_in_dirs(dir.path());
    let (config, data) = stand_in_host(dir.path());
    let socket = dir.path().join("host.sock");
    let record = dir.path().join("host.error");

    fs::remove_file(dir.path().join("code.fd")).unwrap();
    let listener = listen(&socket);
    let died = activate(&listener, &config, &data, dir.path())
        .wait_with_output()
        .unwrap();
    assert!(!died.status.success());
    let journal = String::from_utf8_lossy(&died.stderr);
    assert!(journal.starts_with("nestlet-host: "), "{journal}");
    assert!(
        !journal.contains("Custom {"),
        "Display, not Debug: {journal}"
    );
    let cause = fs::read_to_string(&record).unwrap();
    assert!(
        cause.contains(&format!(
            "firmware code {} is not a file",
            dir.path().join("code.fd").display()
        )),
        "{cause}"
    );
    assert!(journal.contains(cause.trim()), "{journal}");
    assert_eq!(
        fs::metadata(&record).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Like systemd once it gives up: the socket is gone.
    drop(listener);
    fs::remove_file(&socket).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nestlet"))
        .arg("--host")
        .arg(&socket)
        .args(["run", "alpine", "true"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(
        shown.contains(&format!("the host's last start failed: {}", cause.trim())),
        "{shown}"
    );

    fs::write(dir.path().join("code.fd"), b"").unwrap();
    let listener = listen(&socket);
    let host = Kill(activate(&listener, &config, &data, dir.path()));
    let deadline = Instant::now() + Duration::from_secs(20);
    while record.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!record.exists(), "a successful start clears the cause");
    drop(host);
}
