//! `nestlet setup` end to end, without touching the real user: every directory is a temporary
//! one and `systemctl` is a stub on `PATH` that records its arguments.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use nestlet_runtime::install;

struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let rig = Self {
            root: tempfile::tempdir().unwrap(),
        };
        let bin = rig.path("bin");
        fs::create_dir(&bin).unwrap();
        for tool in ["qemu-system-x86_64", "qemu-img", "mkfs.ext4"] {
            script(&bin.join(tool), "exit 0");
        }
        // Like systemd: `is-failed` succeeds only for a failed unit (marked by a `failed-<unit>`
        // file), and `reset-failed` errors on a unit that is not failed or loaded.
        script(
            &bin.join("systemctl"),
            &format!(
                "echo \"$*\" >> {log}\ncase \"$2\" in\n  is-failed) [ -e {root}/failed-$4 ] ;;\n  reset-failed) [ -e {root}/failed-$3 ] || {{ echo \"Unit $3 not loaded.\" >&2; exit 1; }} ;;\nesac",
                log = rig.path("systemctl.log").display(),
                root = rig.root.path().display(),
            ),
        );
        fs::create_dir(rig.path("assets")).unwrap();
        for name in install::GUEST_FILES {
            fs::write(rig.path("assets").join(name), name).unwrap();
        }
        // The embedded manifest pins the real release; these tests use unpublished placeholders.
        let files: Vec<_> = install::GUEST_FILES
            .iter()
            .map(|name| serde_json::json!({ "name": name, "size": 0, "sha256": "0".repeat(64) }))
            .collect();
        fs::write(
            rig.path("placeholder.json"),
            serde_json::json!({ "version": install::VERSION, "base_url": "http://127.0.0.1:1/", "files": files })
                .to_string(),
        )
        .unwrap();
        rig
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn systemctl_calls(&self) -> String {
        fs::read_to_string(self.path("systemctl.log")).unwrap_or_default()
    }

    fn setup(&self, path: &Path, args: &[&str]) -> Output {
        self.command(path, args)
            .env("NESTLET_TEST_GUEST_MANIFEST", self.path("placeholder.json"))
            .output()
            .unwrap()
    }

    /// With the manifest embedded in the binary (the real release digests).
    fn command(&self, path: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nestlet"));
        command
            .arg("setup")
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.path("home"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_CONFIG_HOME", self.path("config"));
        command
    }
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn setup_installs_assets_and_units_and_is_repeatable() {
    let rig = Rig::new();
    let bin = rig.path("bin");
    let first = rig.setup(&bin, &["--assets", rig.path("assets").to_str().unwrap()]);
    let (out, err) = (text(&first.stdout), text(&first.stderr));
    // The machine running this may lack KVM or OVMF; those are reported, never hidden.
    assert!(out.contains("UNVERIFIED"), "{out}\n{err}");
    for name in install::GUEST_FILES {
        let installed = install::guest_dir(&rig.path("data")).join(name);
        assert_eq!(fs::read_to_string(installed).unwrap(), name);
    }
    let units = rig.path("config/systemd/user");
    let host = Path::new(env!("CARGO_BIN_EXE_nestlet-host"))
        .canonicalize()
        .unwrap();
    assert_eq!(
        fs::read_to_string(units.join("nestlet.socket")).unwrap(),
        "[Unit]\nDescription=Nestlet host socket\n\n[Socket]\nListenStream=%t/nestlet/host.sock\nDirectoryMode=0700\nSocketMode=0600\n\n[Install]\nWantedBy=sockets.target\n"
    );
    assert_eq!(
        fs::read_to_string(units.join("nestlet.service")).unwrap(),
        format!(
            "[Unit]\nDescription=Nestlet host\nRequires=nestlet.socket\nAfter=nestlet.socket\n\n[Service]\nExecStart=\"{}\"\nKillMode=mixed\nTimeoutStopSec=60\n",
            host.display()
        )
    );
    assert_eq!(
        rig.systemctl_calls(),
        "--user daemon-reload\n--user is-failed --quiet nestlet.socket\n--user is-failed --quiet nestlet.service\n--user enable --now nestlet.socket\n"
    );
    // Real units pass systemd's own check (copied so nothing real is touched).
    if let Ok(analyze) = which("systemd-analyze") {
        let copy = rig.path("verify");
        fs::create_dir(&copy).unwrap();
        for unit in ["nestlet.socket", "nestlet.service"] {
            fs::copy(units.join(unit), copy.join(unit)).unwrap();
        }
        let verified = Command::new(analyze)
            .args(["--user", "verify"])
            .arg(copy.join("nestlet.socket"))
            .arg(copy.join("nestlet.service"))
            .output()
            .unwrap();
        assert!(verified.status.success(), "{}", text(&verified.stderr));
    }

    // A second run succeeds the same way and rewrites nothing that is current.
    let before = fs::metadata(units.join("nestlet.socket"))
        .unwrap()
        .modified()
        .unwrap();
    let second = rig.setup(&bin, &["--assets", rig.path("assets").to_str().unwrap()]);
    assert_eq!(second.status.code(), first.status.code());
    assert_eq!(
        fs::metadata(units.join("nestlet.socket"))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
    assert_eq!(rig.systemctl_calls().lines().count(), 8);
}

#[test]
fn setup_resets_a_failed_service() {
    let rig = Rig::new();
    // A host that exited before OVMF was installed left the service failed; the socket is fine.
    fs::write(rig.path("failed-nestlet.service"), "").unwrap();
    let output = rig.setup(
        &rig.path("bin"),
        &["--assets", rig.path("assets").to_str().unwrap()],
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("not loaded"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        rig.systemctl_calls()
            .contains("--user reset-failed nestlet.service\n--user enable --now nestlet.socket\n")
    );
    assert!(
        !rig.systemctl_calls()
            .contains("reset-failed nestlet.socket")
    );
}

#[test]
fn no_units_leaves_systemd_alone() {
    let rig = Rig::new();
    let output = rig.setup(
        &rig.path("bin"),
        &[
            "--no-units",
            "--assets",
            rig.path("assets").to_str().unwrap(),
        ],
    );
    assert!(text(&output.stdout).contains("skipped  systemd user units"));
    assert_eq!(rig.systemctl_calls(), "");
    assert!(!rig.path("config").exists());
}

fn linger_setup(rig: &Rig, loginctl: &str) -> Output {
    let bin = rig.path("bin");
    script(
        &bin.join("loginctl"),
        &format!(
            "echo \"$*\" >> {}\n{loginctl}",
            rig.path("loginctl.log").display()
        ),
    );
    rig.setup(
        &bin,
        &[
            "--no-units",
            "--linger",
            "--assets",
            rig.path("assets").to_str().unwrap(),
        ],
    )
}

#[test]
fn linger_flag_enables_linger_and_reports_it() {
    let rig = Rig::new();
    let output = linger_setup(&rig, "exit 0");
    assert!(
        text(&output.stdout).contains("linger enabled"),
        "{}",
        text(&output.stdout)
    );
    assert_eq!(
        fs::read_to_string(rig.path("loginctl.log")).unwrap(),
        "enable-linger\n"
    );
}

#[test]
fn refused_linger_names_the_error_and_the_manual_command() {
    let rig = Rig::new();
    let output = linger_setup(&rig, "echo 'Access denied' >&2; exit 1");
    assert_eq!(output.status.code(), Some(1));
    let (out, err) = (text(&output.stdout), text(&output.stderr));
    assert!(!out.contains("linger enabled"), "{out}");
    assert!(
        err.contains("Access denied") && err.contains("sudo loginctl enable-linger"),
        "{err}"
    );
}

#[test]
fn without_the_flag_linger_is_left_alone() {
    let rig = Rig::new();
    script(&rig.path("bin").join("loginctl"), "exit 1");
    let output = rig.setup(
        &rig.path("bin"),
        &["--assets", rig.path("assets").to_str().unwrap()],
    );
    assert!(
        text(&output.stdout).contains("loginctl enable-linger"),
        "{}",
        text(&output.stdout)
    );
}

#[test]
fn without_published_assets_setup_asks_for_a_directory_and_installs_nothing() {
    let rig = Rig::new();
    let output = rig.setup(&rig.path("bin"), &["--no-units"]);
    assert_eq!(output.status.code(), Some(1));
    let err = text(&output.stderr);
    assert!(
        err.contains("no published guest assets for version") && err.contains("--assets DIR"),
        "{err}"
    );
    assert!(!rig.path("data").exists());
}

#[test]
fn files_that_do_not_match_the_pinned_digests_are_refused_and_installs_nothing() {
    let rig = Rig::new();
    let output = rig
        .command(
            &rig.path("bin"),
            &[
                "--no-units",
                "--assets",
                rig.path("assets").to_str().unwrap(),
            ],
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).contains("kernel"),
        "{}",
        text(&output.stderr)
    );
    assert!(!install::guest_dir(&rig.path("data")).exists());
}

#[test]
fn missing_prerequisites_are_named_and_setup_does_not_claim_success() {
    let rig = Rig::new();
    let empty = rig.path("empty");
    fs::create_dir(&empty).unwrap();
    let output = rig.setup(
        &empty,
        &[
            "--no-units",
            "--assets",
            rig.path("assets").to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = text(&output.stderr);
    // mkfs.ext4 is also searched in /usr/sbin and /sbin, where this machine may have it.
    for tool in ["qemu-system-x86_64", "qemu-img"] {
        assert!(err.contains(&format!("{tool} is not on PATH")), "{err}");
    }
    assert!(err.contains("setup incomplete"), "{err}");
    assert!(!text(&output.stdout).contains("setup done"));
}

fn which(name: &str) -> Result<PathBuf, ()> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .ok_or(())
}

#[test]
fn a_host_without_an_install_fails_naming_setup_whatever_else_is_missing() {
    let rig = Rig::new();
    let config = rig.path("host.json");
    fs::write(&config, "{}").unwrap();
    // An empty PATH: no tool resolves, yet the missing install is what the host reports.
    let output = Command::new(env!("CARGO_BIN_EXE_nestlet-host"))
        .arg(&config)
        .env_clear()
        .env("PATH", rig.path("empty"))
        .env("HOME", rig.path("home"))
        .env("XDG_DATA_HOME", rig.path("data"))
        .env("XDG_STATE_HOME", rig.path("state"))
        .env("XDG_RUNTIME_DIR", rig.path("run"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("run `nestlet setup`"),
        "{}",
        text(&output.stderr)
    );
}
