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

#[test]
fn the_host_serves_a_socket_passed_as_descriptor_three() {
    let dir = private_dir();
    for name in ["store", "cache"] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::set_permissions(dir.path().join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let (config, data) = stand_in_host(dir.path());
    let socket = dir.path().join("host.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let fd = listener.as_raw_fd();
    let mut command = Command::new("sh");
    // `$$` is the shell's PID and `exec` keeps it, so LISTEN_PID names the host.
    command
        .args(["-c", r#"LISTEN_PID=$$ LISTEN_FDS=1 exec "$0" "$1""#])
        .arg(env!("CARGO_BIN_EXE_nestlet-host"))
        .arg(&config)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_RUNTIME_DIR", dir.path().join("no-runtime"))
        .stdin(Stdio::null());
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
    let host = Kill(command.spawn().unwrap());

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
    assert_eq!(output.stdout, b"MACHINE ID\tIMAGE\tSTATE\n");
    assert!(
        !dir.path().join("no-runtime").exists(),
        "no socket was bound of its own"
    );
    drop(host);
}
