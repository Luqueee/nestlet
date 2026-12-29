//! `nestlet daemon install` end to end, without touching the real user: every directory is a temporary
//! one and `systemctl` is a stub on `PATH` that records its arguments.
#![cfg(target_os = "linux")]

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
                "case \" $* \" in *' show '*) ;; *) echo \"$*\" >> {log};; esac\n[ \"$1\" = --user ] && shift\ncase \"$1\" in\n  show) if [ -e {root}/legacy-unknown ]; then echo unknown; elif [ -e {root}/legacy-active ] || [ -e {root}/legacy-enabled ] || [ -e {root}/legacy-disabled ]; then case \"$2\" in --property=LoadState) echo loaded;; --property=ActiveState) if [ -e {root}/legacy-active ]; then echo active; else echo inactive; fi;; --property=UnitFileState) if [ -e {root}/legacy-disabled ]; then echo disabled; else echo enabled; fi;; esac; else echo not-found; fi ;;\n  is-failed) [ -e {root}/failed-$3 ] ;;\n  reset-failed) [ -e {root}/failed-$2 ] || {{ echo \"Unit $2 not loaded.\" >&2; exit 1; }} ;;\nesac",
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
            .args(["daemon", "install", "--user"])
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
    // Written by a child: a parallel test's fork would inherit a descriptor of this process open for
    // writing, and running the script then fails with ETXTBSY.
    let written = Command::new("/bin/sh")
        .args(["-c", r#"printf '#!/bin/sh\n%s\n' "$1" > "$0""#])
        .arg(path)
        .arg(body)
        .status()
        .unwrap();
    assert!(written.success());
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn unknown_legacy_unit_state_blocks_user_install_before_writes() {
    let rig = Rig::new();
    fs::write(rig.path("legacy-unknown"), "").unwrap();
    let output = rig.setup(
        &rig.path("bin"),
        &["--assets", rig.path("assets").to_str().unwrap()],
    );
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("cannot inspect old unit"));
    assert!(!rig.path("data").exists());
    assert!(!rig.path("config").exists());
    assert_eq!(rig.systemctl_calls(), "");
}

#[test]
fn active_legacy_units_are_not_stopped_or_overwritten() {
    let rig = Rig::new();
    fs::write(rig.path("legacy-active"), "").unwrap();
    let output = rig.setup(
        &rig.path("bin"),
        &["--assets", rig.path("assets").to_str().unwrap()],
    );
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("old unit nestlet.socket"));
    assert!(text(&output.stderr).contains("interrupt or destroy"));
    assert!(!rig.path("data").exists());
    assert!(!rig.path("config").exists());
    assert_eq!(rig.systemctl_calls(), "");
}

#[test]
fn inactive_legacy_units_must_be_disabled_unless_units_are_skipped() {
    let rig = Rig::new();
    fs::write(rig.path("legacy-enabled"), "").unwrap();
    let assets = rig.path("assets");
    let args = ["--assets", assets.to_str().unwrap()];
    let output = rig.setup(&rig.path("bin"), &args);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("old unit nestlet.socket"));
    assert!(!rig.path("data").exists());
    assert!(!rig.path("config").exists());
    assert_eq!(rig.systemctl_calls(), "");

    let output = rig.setup(&rig.path("bin"), &["--no-units", "--assets", args[1]]);
    assert!(text(&output.stdout).contains("skipped  systemd units"));
    assert!(install::guest_dir(&rig.path("data")).exists());
    assert_eq!(rig.systemctl_calls(), "");

    fs::remove_file(rig.path("legacy-enabled")).unwrap();
    fs::write(rig.path("legacy-disabled"), "").unwrap();
    let output = rig.setup(&rig.path("bin"), &args);
    assert!(text(&output.stdout).contains("nestletd.socket"));
    assert!(rig.path("config/systemd/user/nestletd.socket").exists());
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
        assert_eq!(fs::read_to_string(installed).unwrap(), *name);
    }
    let units = rig.path("config/systemd/user");
    let host = Path::new(env!("CARGO_BIN_EXE_nestletd"))
        .canonicalize()
        .unwrap();
    assert_eq!(
        fs::read_to_string(units.join("nestletd.socket")).unwrap(),
        "[Unit]\nDescription=Nestlet host socket\n\n[Socket]\nListenStream=%t/nestlet/host.sock\nDirectoryMode=0700\nSocketMode=0600\n\n[Install]\nWantedBy=sockets.target\n"
    );
    assert_eq!(
        fs::read_to_string(units.join("nestletd.service")).unwrap(),
        format!(
            "[Unit]\nDescription=Nestlet host\nRequires=nestletd.socket\nAfter=nestletd.socket\n\n[Service]\nExecStart=\"{}\"\nKillMode=mixed\nTimeoutStopSec=60\n",
            host.display()
        )
    );
    assert_eq!(
        rig.systemctl_calls(),
        "--user daemon-reload\n--user is-failed --quiet nestletd.socket\n--user is-failed --quiet nestletd.service\n--user enable --now nestletd.socket\n"
    );
    // Real units pass systemd's own check (copied so nothing real is touched).
    if let Ok(analyze) = which("systemd-analyze") {
        let copy = rig.path("verify");
        fs::create_dir(&copy).unwrap();
        for unit in ["nestletd.socket", "nestletd.service"] {
            fs::copy(units.join(unit), copy.join(unit)).unwrap();
        }
        let verified = Command::new(analyze)
            .args(["--user", "verify"])
            .arg(copy.join("nestletd.socket"))
            .arg(copy.join("nestletd.service"))
            .output()
            .unwrap();
        assert!(verified.status.success(), "{}", text(&verified.stderr));
    }

    // A second run succeeds the same way and rewrites nothing that is current.
    let before = fs::metadata(units.join("nestletd.socket"))
        .unwrap()
        .modified()
        .unwrap();
    let second = rig.setup(&bin, &["--assets", rig.path("assets").to_str().unwrap()]);
    assert_eq!(second.status.code(), first.status.code());
    assert_eq!(
        fs::metadata(units.join("nestletd.socket"))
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
    fs::write(rig.path("failed-nestletd.service"), "").unwrap();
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
        rig.systemctl_calls().contains(
            "--user reset-failed nestletd.service\n--user enable --now nestletd.socket\n"
        ),
        "{}\n{}",
        rig.systemctl_calls(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !rig.systemctl_calls()
            .contains("reset-failed nestletd.socket")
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
    assert!(text(&output.stdout).contains("skipped  systemd units (--no-units)"));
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
    assert!(err.contains("daemon install incomplete"), "{err}");
    assert!(!text(&output.stdout).contains("daemon install done"));
}

fn which(name: &str) -> Result<PathBuf, ()> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .ok_or(())
}

#[test]
fn the_state_version_needs_no_host_and_creates_nothing() {
    let rig = Rig::new();
    let entries = || fs::read_dir(rig.path("")).unwrap().count();
    let before = entries();
    let output = Command::new(env!("CARGO_BIN_EXE_nestletd"))
        .arg("--state-version")
        .env_clear()
        .env("HOME", rig.path("home"))
        .env("XDG_DATA_HOME", rig.path("data"))
        .env("XDG_STATE_HOME", rig.path("state"))
        .env("XDG_RUNTIME_DIR", rig.path("run"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).trim().parse::<u32>().unwrap() > 0);
    assert_eq!(entries(), before);
}

#[test]
fn a_host_without_an_install_fails_naming_setup_whatever_else_is_missing() {
    let rig = Rig::new();
    let config = rig.path("host.json");
    fs::write(&config, "{}").unwrap();
    // An empty PATH: no tool resolves, yet the missing install is what the host reports.
    let output = Command::new(env!("CARGO_BIN_EXE_nestletd"))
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
        text(&output.stderr).contains("run `nestlet daemon install --user`"),
        "{}",
        text(&output.stderr)
    );
}

/// A system setup run by a copy of `nestlet` that lives under a user's home, next to a stand-in
/// host, with every system location redirected into the rig. `real_digests` checks the assets
/// against the digests embedded in the binary instead of the placeholders.
fn system_setup(rig: &Rig, real_digests: bool) -> Output {
    system_setup_with(rig, real_digests, &[])
}

fn system_setup_with(rig: &Rig, real_digests: bool, extra: &[&str]) -> Output {
    let home_bin = rig.path("home/bin");
    fs::create_dir_all(&home_bin).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_nestlet"), home_bin.join("nestlet")).unwrap();
    let mut command = Command::new(home_bin.join("nestlet"));
    command
        .args([
            "daemon",
            "install",
            "--assets",
            rig.path("assets").to_str().unwrap(),
        ])
        .args(extra)
        .env_clear()
        .env("PATH", rig.path("bin"))
        .env("NESTLET_TEST_SYSTEM_ROOT", rig.path("sys"));
    if !real_digests {
        command.env("NESTLET_TEST_GUEST_MANIFEST", rig.path("placeholder.json"));
    }
    // A parallel test's fork can still hold the copy's write descriptor for a moment (ETXTBSY).
    loop {
        match command.output() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result.unwrap(),
        }
    }
}

fn stand_in_host(rig: &Rig, body: &str) {
    let host = rig.path("home/bin/nestletd");
    fs::create_dir_all(host.parent().unwrap()).unwrap();
    script(&host, body);
}

fn system_host(rig: &Rig) -> PathBuf {
    rig.path("sys")
        .join(install::SYSTEM_HOST_BINARY.trim_start_matches('/'))
}

fn system_unit(rig: &Rig, name: &str) -> String {
    fs::read_to_string(rig.path("sys/etc/systemd/system").join(name)).unwrap_or_default()
}

const SYSTEM_CALLS: &str = "daemon-reload\nis-failed --quiet nestletd.socket\nis-failed --quiet nestletd.service\nenable --now nestletd.socket\ntry-restart nestletd.service\n";

#[test]
fn system_setup_refuses_active_or_enabled_legacy_units_before_writing() {
    for legacy in ["legacy-active", "legacy-enabled", "legacy-unknown"] {
        let rig = Rig::new();
        stand_in_host(&rig, "echo host");
        fs::write(rig.path(legacy), "").unwrap();
        let output = system_setup(&rig, false);
        assert!(!output.status.success());
        assert!(text(&output.stderr).contains("old unit nestlet.socket"));
        assert!(!rig.path("sys").exists());
        assert_eq!(rig.systemctl_calls(), "");
    }
    let rig = Rig::new();
    stand_in_host(&rig, "echo host");
    fs::write(rig.path("legacy-disabled"), "").unwrap();
    let output = system_setup(&rig, false);
    assert!(text(&output.stdout).contains("host binary installed"));
    assert!(system_unit(&rig, "nestletd.socket").contains("ListenStream"));
}

#[test]
fn system_setup_without_units_does_not_inspect_or_install_them() {
    let rig = Rig::new();
    fs::write(rig.path("legacy-active"), "").unwrap();
    let output = system_setup_with(&rig, false, &["--no-units"]);
    assert!(text(&output.stdout).contains("skipped  systemd units"));
    assert_eq!(rig.systemctl_calls(), "");
    assert!(!system_host(&rig).exists());
    assert_eq!(system_unit(&rig, "nestletd.service"), "");
    assert!(
        rig.path("sys")
            .join(install::system_guest_dir().strip_prefix("/").unwrap())
            .exists()
    );
}

#[test]
fn system_setup_copies_the_host_and_installs_assets_and_units() {
    let rig = Rig::new();
    stand_in_host(&rig, "echo one");
    let output = system_setup(&rig, false);
    let err = text(&output.stderr);
    assert!(
        text(&output.stdout).contains("host binary installed"),
        "{err}"
    );
    // The unit runs the copy, never the file `nestlet` was found next to.
    let host = system_host(&rig);
    assert_eq!(fs::read_to_string(&host).unwrap(), "#!/bin/sh\necho one\n");
    assert_eq!(
        fs::metadata(&host).unwrap().permissions().mode() & 0o7777,
        0o755
    );
    let service = system_unit(&rig, "nestletd.service");
    assert!(
        service.contains(&format!("ExecStart=\"{}\" --system\n", host.display())),
        "{service}"
    );
    assert!(!service.contains("home/bin"), "{service}");
    let socket = system_unit(&rig, "nestletd.socket");
    assert!(
        socket
            .contains("ListenStream=/run/nestlet/host.sock\nDirectoryMode=0755\nSocketMode=0666\n"),
        "{socket}"
    );
    for name in install::GUEST_FILES {
        let installed = rig
            .path("sys")
            .join(install::system_guest_dir().strip_prefix("/").unwrap())
            .join(name);
        assert_eq!(fs::read_to_string(installed).unwrap(), *name);
    }
    assert_eq!(rig.systemctl_calls(), SYSTEM_CALLS);
    // Nothing leaks into the user locations or leaves a temporary file beside the binary.
    assert!(!rig.path("config").exists() && !rig.path("data").exists());
    assert_eq!(fs::read_dir(host.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_system_digest_mismatch_installs_nothing_and_leaves_no_temporary_files() {
    let rig = Rig::new();
    stand_in_host(&rig, "echo one");
    let output = system_setup(&rig, true);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).contains("kernel"),
        "{}",
        text(&output.stderr)
    );
    assert!(!system_host(&rig).exists());
    assert_eq!(system_unit(&rig, "nestletd.service"), "");
    assert_eq!(rig.systemctl_calls(), "");
    let guest = rig
        .path("sys")
        .join(install::system_guest_dir().strip_prefix("/").unwrap());
    assert!(!guest.exists());
    assert_eq!(fs::read_dir(guest.parent().unwrap()).unwrap().count(), 0);
}

#[test]
fn a_system_setup_over_an_older_install_brings_everything_up_to_date() {
    let rig = Rig::new();
    stand_in_host(&rig, "echo old");
    system_setup(&rig, false);
    // What an older version left: another host, other units, damaged assets.
    stand_in_host(&rig, "echo new");
    let units = rig.path("sys/etc/systemd/system");
    fs::write(units.join("nestletd.service"), "old").unwrap();
    fs::write(units.join("nestletd.socket"), "old").unwrap();
    let guest = rig
        .path("sys")
        .join(install::system_guest_dir().strip_prefix("/").unwrap());
    fs::write(guest.join("kernel"), "old").unwrap();
    // Without KVM or OVMF the run still installs everything and ends reporting them.
    system_setup(&rig, false);
    assert_eq!(
        fs::read_to_string(system_host(&rig)).unwrap(),
        "#!/bin/sh\necho new\n"
    );
    assert!(system_unit(&rig, "nestletd.service").contains("--system"));
    assert!(system_unit(&rig, "nestletd.socket").contains("SocketMode=0666"));
    assert_eq!(fs::read_to_string(guest.join("kernel")).unwrap(), "kernel");
    // The running host is replaced: the service is restarted by the second run too.
    assert_eq!(
        rig.systemctl_calls(),
        format!("{SYSTEM_CALLS}{SYSTEM_CALLS}")
    );
}
