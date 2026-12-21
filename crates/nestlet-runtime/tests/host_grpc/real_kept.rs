//! Opt-in real-QEMU tests of detached machines across a host restart: a machine that was
//! running when the host was stopped comes back stopped, boots again and has its files; one
//! whose host was killed while it ran is removed, and one that was stopped is kept.

use std::{
    env, fs,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tokio::time::timeout;

use super::cli::{capture, kept_machine, success};
use super::{Launcher, WAIT, channel, launch_with, load_fixtures};

struct Fx {
    host: Launcher,
    root: tempfile::TempDir,
}

impl Fx {
    async fn new() -> Self {
        let agent = PathBuf::from(env::var_os("NESTLET_FOREGROUND_AGENT").unwrap());
        let shell = PathBuf::from(env::var_os("NESTLET_CLI_SMOKE_SHELL").unwrap());
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let host = launch_with(root.path(), Some(&agent), Some(&shell), false);
        fs::write(&host.gate, b"").unwrap();
        let fx = Self { host, root };
        let observer = timeout(WAIT, channel(fx.socket())).await.unwrap();
        load_fixtures(&observer, fx.root.path()).await;
        fx
    }

    fn socket(&self) -> PathBuf {
        self.root.path().join("host.sock")
    }

    fn machines(&self) -> PathBuf {
        self.root.path().join("store/machines")
    }

    /// Directories of machines in the store.
    fn kept(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.machines())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Whether a QEMU of this test is still running; a host's own command line names the
    /// directory too, so the pattern needs the QEMU's name.
    fn leftovers(&self) -> bool {
        Command::new("pgrep")
            .args([
                "-f",
                &format!("qemu-system.*{}", self.root.path().display()),
            ])
            .status()
            .unwrap()
            .success()
    }

    /// Start the host again once it has ended.
    async fn restart(&mut self) {
        let _ = fs::remove_file(self.socket());
        self.host.respawn();
        timeout(WAIT, channel(self.socket())).await.unwrap();
    }

    async fn run(&self, args: &[&str]) -> Output {
        capture(&self.socket(), args, None).await
    }

    async fn ps(&self) -> String {
        let output = self.run(&["ps"]).await;
        success(&output, 0);
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    async fn marker(&self, machine: &str) -> Vec<u8> {
        let output = self
            .run(&["exec", machine, "/bin/busybox", "cat", "/marker"])
            .await;
        success(&output, 0);
        output.stdout
    }

    /// The cache holds the prepared image disks; a kept machine must not need them.
    fn clear_cache(&self) {
        for entry in fs::read_dir(&self.host.cache).unwrap().flatten() {
            if entry.file_name() == ".run" {
                continue;
            }
            let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn dir_of(path: &Path) -> bool {
    path.exists()
}

#[tokio::test]
#[ignore = "requires QEMU/KVM, pinned control fixture, rebuilt static guest agent and static BusyBox shell"]
async fn real_qemu_a_detached_machine_survives_the_host_stopping() {
    let mut fx = Fx::new().await;
    let first = fx
        .run(&[
            "run",
            "--name",
            "box",
            "fixture",
            "/bin/sh",
            "-c",
            "echo kept > /marker",
        ])
        .await;
    success(&first, 0);
    let id = kept_machine(&first.stderr);
    assert_eq!(fx.kept(), std::slice::from_ref(&id));
    // A machine that does not outlive its host is not kept.
    let temporary = fx
        .run(&["run", "--rm", "fixture", "/bin/busybox", "true"])
        .await;
    success(&temporary, 0);

    // The host stops while the machine runs: it powers off, is kept, and the host exits 0.
    assert_eq!(fx.host.end(libc::SIGTERM).code(), Some(0));
    assert!(!fx.leftovers(), "a process of the host is left");
    assert!(!fx.host.has_instance_files());
    assert_eq!(fx.kept(), std::slice::from_ref(&id));

    fx.restart().await;
    assert!(
        fx.ps().await.contains("box\tstopped\tfixture\t—\t"),
        "{}",
        fx.ps().await
    );
    // Its disks do not depend on the cache or on a shared base.
    fx.clear_cache();
    let started = fx.run(&["start", "box"]).await;
    success(&started, 0);
    assert_eq!(fx.marker("box").await, b"kept\n");
    let written = fx
        .run(&["exec", "box", "/bin/sh", "-c", "echo again >> /marker"])
        .await;
    success(&written, 0);

    // A stopped machine is kept as well, and a second restart keeps what the first run wrote.
    success(&fx.run(&["stop", "box"]).await, 0);
    assert_eq!(fx.host.end(libc::SIGTERM).code(), Some(0));
    fx.restart().await;
    assert!(fx.ps().await.contains("box\tstopped\tfixture\t—\t"));
    success(&fx.run(&["start", "box"]).await, 0);
    assert_eq!(fx.marker("box").await, b"kept\nagain\n");

    // Removing it removes its directory.
    success(&fx.run(&["rm", "-f", "box"]).await, 0);
    assert!(fx.kept().is_empty(), "{:?}", fx.kept());
    assert!(!dir_of(&fx.machines().join(&id)));
    assert_eq!(fx.ps().await, "NAME\tSTATUS\tIMAGE\tUPTIME\tRESOURCES\n");
}

#[tokio::test]
#[ignore = "requires QEMU/KVM, pinned control fixture, rebuilt static guest agent and static BusyBox shell"]
async fn real_qemu_a_killed_host_loses_the_machine_that_ran_and_keeps_the_one_that_was_stopped() {
    let mut fx = Fx::new().await;
    let running = fx
        .run(&[
            "run",
            "--name",
            "ran",
            "fixture",
            "/bin/sh",
            "-c",
            "echo ran > /marker",
        ])
        .await;
    success(&running, 0);
    let ran = kept_machine(&running.stderr);
    let stopped = fx
        .run(&[
            "run",
            "--name",
            "idle",
            "fixture",
            "/bin/sh",
            "-c",
            "echo idle > /marker",
        ])
        .await;
    success(&stopped, 0);
    let idle = kept_machine(&stopped.stderr);
    success(&fx.run(&["stop", "idle"]).await, 0);

    assert!(fx.host.end(libc::SIGKILL).signal().is_some());
    fx.restart().await;
    let ps = fx.ps().await;
    assert!(ps.contains("idle\tstopped\tfixture\t—\t"), "{ps}");
    assert!(!ps.lines().any(|line| line.starts_with("ran\t")), "{ps}");
    assert!(!fx.kept().contains(&ran));
    assert_eq!(fx.kept(), std::slice::from_ref(&idle));
    assert!(!fx.leftovers(), "the killed host left a process");
    success(&fx.run(&["start", "idle"]).await, 0);
    assert_eq!(fx.marker("idle").await, b"idle\n");
}

#[tokio::test]
#[ignore = "requires real QEMU/KVM, passt, pinned control fixture, rebuilt static guest agent and static BusyBox shell"]
async fn real_qemu_a_detached_machine_on_the_nat_network_is_kept_and_restarts() {
    let mut fx = Fx::new().await;
    let first = fx
        .run(&[
            "run",
            "--network",
            "--name",
            "net",
            "fixture",
            "/bin/sh",
            "-c",
            "echo net > /marker",
        ])
        .await;
    success(&first, 0);
    let id = kept_machine(&first.stderr);
    let passts = || {
        Command::new("pgrep")
            .args(["-x", "passt"])
            .status()
            .unwrap()
            .success()
    };
    assert!(passts(), "a NAT machine has a passt");
    assert_eq!(fx.host.end(libc::SIGTERM).code(), Some(0));
    assert!(
        !passts() && !fx.leftovers(),
        "the stopped host left a process"
    );
    fx.restart().await;
    assert!(fx.ps().await.contains("net\tstopped\tfixture\t—\t"));
    assert_eq!(fx.kept(), std::slice::from_ref(&id));
    success(&fx.run(&["start", "net"]).await, 0);
    assert!(passts(), "the restarted machine has its passt again");
    assert_eq!(fx.marker("net").await, b"net\n");
    // Stopped by hand and started again, it still works.
    success(&fx.run(&["stop", "net"]).await, 0);
    success(&fx.run(&["start", "net"]).await, 0);
    assert_eq!(fx.marker("net").await, b"net\n");
}
