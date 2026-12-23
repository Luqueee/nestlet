//! `nestlet update` end to end in temporary directories. The published releases are a directory
//! (`NESTLET_TEST_RELEASES`), their programs are scripts that record how they are called, and
//! `systemctl` is a stub on `PATH`.
#![cfg(target_os = "linux")]

use std::{
    fs,
    io::Write,
    os::{fd::FromRawFd, unix::fs::PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use nestlet_runtime::{SCHEMA_VERSION as STATE, install::VERSION};

struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    /// The CLI under test and a `nestletd` of its version, installed together.
    fn new() -> Self {
        let rig = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for dir in ["path", "home/bin", "releases", "sys"] {
            fs::create_dir_all(rig.path(dir)).unwrap();
        }
        // Copied by a child for the same reason as in `script`.
        let copied = Command::new("cp")
            .arg(env!("CARGO_BIN_EXE_nestlet"))
            .arg(rig.path("home/bin/nestlet"))
            .status()
            .unwrap();
        assert!(copied.success());
        rig.daemon("home/bin/nestletd", VERSION, Some(STATE));
        let root = rig.root.path().display();
        script(
            &rig.path("path/systemctl"),
            &format!(
                "echo \"systemctl $*\" >> {root}/log\nscope=system\n[ \"$1\" = --user ] && scope=user && shift\ncase \"$1\" in show) if [ -e {root}/running-$scope ]; then echo active; else echo inactive; fi;; esac"
            ),
        );
        rig
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn daemon(&self, path: &str, version: &str, state: Option<i64>) {
        fs::create_dir_all(self.path(path).parent().unwrap()).unwrap();
        script(&self.path(path), &daemon_body(version, state));
    }

    fn system_daemon(&self, version: &str, state: Option<i64>) {
        self.daemon("sys/usr/local/libexec/nestlet/nestletd", version, state);
    }

    fn user_units(&self) {
        let dir = self.path("home/.config/systemd/user");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("nestletd.service"), "").unwrap();
    }

    /// Publish these versions; the archive of each has a daemon with that state version.
    fn publish(&self, releases: &[(&str, Option<i64>)]) {
        let mut list = vec![serde_json::json!({
            "tag_name": "v99.9.9", "draft": true, "assets": [asset("99.9.9", "uploaded")]
        })];
        list.push(serde_json::json!({
            "tag_name": "v99.9.8", "draft": false, "assets": [asset("99.9.8", "starter")]
        }));
        for (version, state) in releases {
            list.push(serde_json::json!({
                "tag_name": format!("v{version}"), "draft": false, "assets": [asset(version, "uploaded")]
            }));
            let stage = self.path(&format!("stage-{version}"));
            fs::create_dir_all(stage.join("bin")).unwrap();
            script(&stage.join("bin/nestletd"), &daemon_body(version, *state));
            let root = self.root.path().display();
            script(
                &stage.join("bin/nestlet"),
                &format!(
                    "case \"$1\" in\n  --version) echo \"nestlet {version}\";;\n  completion) echo \"{version} $2\";;\n  *) echo \"nestlet $*\" >> {root}/log; case \"$*\" in *--user*) scope=user;; *) scope=system;; esac; [ ! -e {root}/refuse-$scope ];;\nesac"
                ),
            );
            let packed = Command::new("tar")
                .arg("-czf")
                .arg(self.path("releases").join(archive(version)))
                .arg("-C")
                .arg(&stage)
                .arg("bin")
                .status()
                .unwrap();
            assert!(packed.success());
        }
        fs::write(
            self.path("releases/releases.json"),
            serde_json::to_string(&list).unwrap(),
        )
        .unwrap();
    }

    /// Publish a build of a branch, next to the releases of `publish`.
    fn publish_branch(&self, branch: &str, version: &str, state: i64) {
        self.publish(&[(version, Some(state)), (VERSION, Some(STATE))]);
        let releases = self.path("releases");
        fs::write(
            releases.join("releases.json"),
            serde_json::json!([{
                "tag_name": format!("v{VERSION}"), "draft": false, "assets": [asset(VERSION, "uploaded")]
            }])
            .to_string(),
        )
        .unwrap();
        fs::write(
            releases.join("branches.json"),
            serde_json::json!({ branch: version }).to_string(),
        )
        .unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.path("home/bin/nestlet"));
        command
            .arg("update")
            .args(args)
            .env_clear()
            .env("PATH", self.path("path"))
            .env("HOME", self.path("home"))
            .env("NESTLET_TEST_RELEASES", self.path("releases"))
            .env("NESTLET_TEST_SYSTEM_ROOT", self.path("sys"))
            .stdin(Stdio::null());
        command
    }

    fn update(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// With a terminal as standard input where the user has typed `answer`.
    fn answer(&self, answer: &str) -> Output {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: both descriptors are writable; the optional arguments are null.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        // SAFETY: `openpty` returned two new descriptors that nothing else owns.
        let (mut master, slave) =
            unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
        master.write_all(answer.as_bytes()).unwrap();
        self.command(&[]).stdin(slave).output().unwrap()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.path("log")).unwrap_or_default()
    }

    fn channel(&self) -> Option<String> {
        fs::read_to_string(self.path("home/.local/state/nestlet/channel")).ok()
    }

    fn installed(&self, name: &str) -> String {
        let output = Command::new(self.path("home/bin").join(name))
            .arg("--version")
            .output()
            .unwrap();
        text(&output.stdout).trim().to_owned()
    }

    fn assert_version(&self, version: &str) {
        assert_eq!(self.installed("nestlet"), format!("nestlet {version}"));
        assert_eq!(self.installed("nestletd"), format!("nestletd {version}"));
        // Neither a success nor a refusal leaves staged files next to the programs.
        assert_eq!(fs::read_dir(self.path("home/bin")).unwrap().count(), 2);
    }

    fn assert_unchanged(&self, output: &Output) {
        assert!(!output.status.success(), "{}", text(&output.stdout));
        self.assert_version(VERSION);
        assert!(!self.log().contains("nestlet daemon"), "{}", self.log());
        assert_eq!(self.channel(), None);
    }
}

fn archive(version: &str) -> String {
    format!("nestlet-{version}-x86_64-linux-musl.tar.gz")
}

fn asset(version: &str, state: &str) -> serde_json::Value {
    serde_json::json!({ "name": archive(version), "state": state })
}

fn daemon_body(version: &str, state: Option<i64>) -> String {
    let state = state.map_or("exit 1".to_owned(), |state| format!("echo {state}"));
    format!(
        "case \"$1\" in --version) echo \"nestletd {version}\";; --state-version) {state};; esac"
    )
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

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        text(&output.stdout),
        text(&output.stderr)
    );
}

#[test]
fn updates_the_programs_the_user_daemon_and_the_installed_completion() {
    let rig = Rig::new();
    rig.publish(&[
        ("99.0.0", Some(STATE + 1)),
        ("98.0.0", Some(STATE)),
        ("99.0.1-dev.1", Some(STATE + 1)),
    ]);
    rig.user_units();
    let data = rig.path("home/.local/share/nestlet");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("completion.zsh"), "old").unwrap();
    success(&rig.update(&[]));
    rig.assert_version("99.0.0");
    assert_eq!(
        fs::read_to_string(data.join("completion.zsh")).unwrap(),
        "99.0.0 zsh\n"
    );
    // A completion that was not installed is not added.
    assert!(!data.join("completion.bash").exists());
    let log = rig.log();
    assert!(
        log.ends_with(
            "nestlet daemon install --user\nsystemctl --user try-restart nestletd.service\n"
        ),
        "{log}"
    );
}

#[test]
fn nothing_newer_changes_nothing() {
    let rig = Rig::new();
    // Neither the draft nor the release still uploading that `publish` adds counts.
    // The crate may be at a development version, which `stable` does not offer: it is then ahead.
    rig.publish(&[
        ("0.0.1", Some(STATE)),
        (VERSION, Some(STATE)),
        ("99.0.0-dev.1", Some(STATE)),
    ]);
    rig.system_daemon(VERSION, Some(STATE));
    let output = rig.update(&[]);
    success(&output);
    assert!(text(&output.stdout).contains("up to date"));
    rig.assert_version(VERSION);
    assert_eq!(rig.log(), "");
}

#[test]
fn a_release_that_fails_verification_or_a_read_only_directory_changes_nothing() {
    let rig = Rig::new();
    rig.publish(&[("99.0.0", Some(STATE))]);
    rig.system_daemon(VERSION, Some(STATE));
    fs::remove_file(rig.path("releases").join(archive("99.0.0"))).unwrap();
    rig.assert_unchanged(&rig.update(&["--channel", "dev"]));

    if !rustix::process::geteuid().is_root() {
        rig.publish(&[("99.0.0", Some(STATE))]);
        let bin = rig.path("home/bin");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o555)).unwrap();
        let output = rig.update(&[]);
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        rig.assert_unchanged(&output);
        assert!(text(&output.stderr).contains(bin.to_str().unwrap()));
    }
}

#[test]
fn a_running_daemon_restarts_only_with_consent() {
    let rig = Rig::new();
    rig.publish(&[("99.0.0", Some(STATE))]);
    rig.system_daemon(VERSION, Some(STATE));
    fs::write(rig.path("running-system"), "").unwrap();

    let output = rig.update(&[]);
    rig.assert_unchanged(&output);
    assert!(text(&output.stderr).contains("--yes"));
    for answer in ["n\n", "\n"] {
        let output = rig.answer(answer);
        rig.assert_unchanged(&output);
        assert!(text(&output.stderr).contains("other users"));
    }

    success(&rig.answer("y\n"));
    rig.assert_version("99.0.0");
    assert!(rig.log().ends_with("nestlet daemon install\n"));

    let rig = Rig::new();
    rig.publish(&[("99.0.0", Some(STATE))]);
    rig.user_units();
    fs::write(rig.path("running-user"), "").unwrap();
    success(&rig.update(&["--yes"]));
    rig.assert_version("99.0.0");
}

#[test]
fn a_daemon_that_could_not_be_updated_is_named_and_the_next_run_finishes() {
    let rig = Rig::new();
    rig.publish(&[("99.0.0", Some(STATE))]);
    rig.user_units();
    rig.system_daemon(VERSION, Some(STATE));
    fs::write(rig.path("refuse-system"), "").unwrap();
    let output = rig.update(&[]);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("run `nestlet daemon install`"));
    rig.assert_version("99.0.0");
    // The other daemon is still updated.
    assert!(rig.log().contains("try-restart"));

    // The same state seen by the CLI under test: it is current and the system daemon is not.
    let rig = Rig::new();
    rig.publish(&[("0.0.1", Some(STATE)), (VERSION, Some(STATE))]);
    rig.system_daemon("0.0.1", None);
    fs::write(rig.path("running-system"), "").unwrap();
    let output = rig.update(&[]);
    assert!(text(&output.stderr).contains("--yes"));
}

#[test]
fn an_update_stopped_between_the_two_programs_is_finished() {
    let rig = Rig::new();
    rig.publish(&[("99.0.0", Some(STATE + 1))]);
    rig.daemon("home/bin/nestletd", "99.0.0", Some(STATE + 1));
    success(&rig.update(&[]));
    rig.assert_version("99.0.0");
}

#[test]
fn the_channel_is_remembered_and_only_an_explicit_one_goes_back() {
    let rig = Rig::new();
    rig.publish(&[
        ("0.0.1", Some(STATE)),
        ("99.0.0-dev.2", Some(STATE)),
        ("99.0.0-dev.10", Some(STATE)),
    ]);
    // Ahead of its channel: it stays, and so does a system daemon another user updated.
    rig.system_daemon("98.0.0", Some(STATE + 2));
    let output = rig.update(&[]);
    success(&output);
    assert!(text(&output.stdout).contains("--channel stable` goes back"));
    rig.assert_version(VERSION);

    fs::remove_dir_all(rig.path("sys")).unwrap();
    success(&rig.update(&["--channel=dev"]));
    rig.assert_version("99.0.0-dev.10");
    assert_eq!(rig.channel().as_deref(), Some("dev\n"));

    let rig = Rig::new();
    rig.publish(&[("0.0.1", Some(STATE)), ("99.0.0-dev.1", Some(STATE))]);
    fs::create_dir_all(rig.path("home/.local/state/nestlet")).unwrap();
    fs::write(rig.path("home/.local/state/nestlet/channel"), "dev\n").unwrap();
    success(&rig.update(&["--channel", "stable"]));
    rig.assert_version("0.0.1");
    assert_eq!(rig.channel().as_deref(), Some("stable\n"));

    let rig = Rig::new();
    let output = rig.update(&["--channel", "beta"]);
    rig.assert_unchanged(&output);
    assert!(text(&output.stderr).contains("`stable` or `dev`"));
}

#[test]
fn a_version_that_cannot_open_the_state_is_refused() {
    // Older than the CLI, older than the system daemon it would replace, and unable to tell.
    for (offered, system) in [
        (Some(STATE - 1), None),
        (Some(STATE), Some(STATE + 1)),
        (None, None),
    ] {
        let rig = Rig::new();
        rig.publish(&[("0.0.1", offered)]);
        if let Some(state) = system {
            rig.system_daemon("0.0.2", Some(state));
        }
        let output = rig.update(&["--channel", "stable", "--yes"]);
        rig.assert_unchanged(&output);
        let failure = text(&output.stderr);
        assert!(
            failure.contains("0.0.1") && failure.contains("nothing changed"),
            "{failure}"
        );
    }
}

#[test]
fn a_branch_is_installed_followed_and_left() {
    let first = format!("{VERSION}+1a2b3c4d");
    let rig = Rig::new();
    rig.publish_branch("feat/x", &first, STATE);
    // The same number published is still another build.
    rig.system_daemon(VERSION, Some(STATE));
    success(&rig.update(&["--branch", "feat/x"]));
    rig.assert_version(&first);
    assert_eq!(rig.channel().as_deref(), Some("branch feat/x\n"));
    assert!(rig.log().ends_with("nestlet daemon install\n"));

    // Without options it takes the newest build of the remembered branch.
    let rig = Rig::new();
    let second = format!("{VERSION}+5e6f7a8b");
    rig.publish_branch("feat/x", &second, STATE);
    let state = rig.path("home/.local/state/nestlet");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("channel"), "branch feat/x\n").unwrap();
    success(&rig.update(&[]));
    rig.assert_version(&second);

    // Back to the published version, whose number is the same.
    let rig = Rig::new();
    rig.publish_branch("feat/x", &first, STATE);
    rig.daemon("home/bin/nestletd", &first, Some(STATE));
    let channel = if VERSION.contains("-dev.") {
        "dev"
    } else {
        "stable"
    };
    success(&rig.update(&["--channel", channel]));
    rig.assert_version(VERSION);
    assert_eq!(rig.channel(), Some(format!("{channel}\n")));
}

#[test]
fn a_branch_without_a_build_or_a_wrong_choice_changes_nothing() {
    let rig = Rig::new();
    rig.publish_branch("feat/x", &format!("{VERSION}+1a2b3c4d"), STATE);
    for args in [
        &["--branch", "feat/y"][..],
        &["--branch", ""],
        &["--branch", "a b"],
        &["--branch"],
        &["--branch", "feat/x", "--channel", "dev"],
    ] {
        rig.assert_unchanged(&rig.update(args));
    }
}

#[test]
fn a_branch_with_a_newer_state_database_asks_even_without_a_daemon() {
    let version = format!("{VERSION}+1a2b3c4d");
    let rig = Rig::new();
    rig.publish_branch("feat/x", &version, STATE + 1);
    let output = rig.update(&["--branch", "feat/x"]);
    rig.assert_unchanged(&output);
    assert!(text(&output.stdout).contains("state database"));
    assert!(text(&output.stderr).contains("--yes"));
    success(&rig.update(&["--branch", "feat/x", "--yes"]));
    rig.assert_version(&version);
}
