//! `nestlet update` of macOS and Windows end to end, in the layout of the installers inside a
//! temporary directory. The published releases are a directory (`NESTLET_TEST_RELEASES`), and their
//! programs are copies of this test, which records how it is called and stands in for the host: the
//! launch agent, or a `Run` key of its own. No test reaches the real host of this user.
//!
//! `NESTLET_TEST_CLI` names the `nestlet` to test where the tests run away from their build.

#[cfg(any(target_os = "macos", windows))]
fn main() {
    native::main();
}

#[cfg(not(any(target_os = "macos", windows)))]
fn main() {}

#[cfg(any(target_os = "macos", windows))]
mod native {
    use std::{
        env,
        fs::{self, OpenOptions},
        io::Write,
        path::{Path, PathBuf},
        process::{self, Command, Output, Stdio},
    };

    use nestlet_runtime::{SCHEMA_VERSION as STATE, install::VERSION};
    use nestlet_vmm::sys;

    pub fn main() {
        stand_in();
        let tests: &[(&str, fn())] = &[
            (
                "updates_the_programs_the_host_and_keeps_the_previous_version",
                updates_the_programs_the_host_and_keeps_the_previous_version,
            ),
            (
                "nothing_newer_changes_nothing",
                nothing_newer_changes_nothing,
            ),
            (
                "without_a_host_only_the_programs_change",
                without_a_host_only_the_programs_change,
            ),
            (
                "a_bad_release_changes_nothing",
                a_bad_release_changes_nothing,
            ),
            (
                "a_refused_question_changes_nothing",
                a_refused_question_changes_nothing,
            ),
            ("a_stopped_host_ends_stopped", a_stopped_host_ends_stopped),
            (
                "a_second_run_finishes_the_host",
                a_second_run_finishes_the_host,
            ),
            (
                "a_lower_state_database_is_refused",
                a_lower_state_database_is_refused,
            ),
            (
                "another_layout_is_refused_naming_the_installer",
                another_layout_is_refused_naming_the_installer,
            ),
            (
                "a_branch_is_refused_naming_the_system",
                a_branch_is_refused_naming_the_system,
            ),
        ];
        // As with the usual harness, an argument selects tests by name.
        let filter = env::args().skip(1).find(|arg| !arg.starts_with('-'));
        for (name, test) in tests {
            if filter.as_ref().is_none_or(|filter| name.contains(filter)) {
                test();
                println!("test {name} ... ok");
            }
        }
    }

    /// What this program does when it is installed as `nestlet` or `nestletd`: the file `stand-in`
    /// next to it has its version and state database.
    fn stand_in() {
        let exe = sys::canonicalize(env::current_exe().unwrap()).unwrap();
        let name = exe.file_stem().unwrap().to_str().unwrap().to_owned();
        if name != "nestlet" && name != "nestletd" {
            return;
        }
        let said = fs::read_to_string(exe.with_file_name("stand-in")).unwrap();
        let (version, state) = said.split_once('\n').unwrap();
        let args: Vec<String> = env::args().skip(1).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args[..] {
            ["--version"] => println!("{name} {version}"),
            ["--state-version"] if state != "none" => println!("{state}"),
            ["completion", shell] => println!("{version} {shell}"),
            ["daemon", action] => {
                let root = PathBuf::from(env::var_os("STAND_IN_ROOT").unwrap());
                let mut log = OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(root.join("log"))
                    .unwrap();
                writeln!(log, "daemon {action}").unwrap();
                let running = root.join("running");
                match action {
                    "status" => println!(
                        "DAEMON  {}",
                        if running.exists() {
                            "RUNNING"
                        } else {
                            "STOPPED"
                        }
                    ),
                    "install" if !root.join("refuse").exists() => {
                        write_entry(&root, exe.parent().unwrap());
                        fs::write(running, "").unwrap();
                    }
                    "stop" => {
                        let _ = fs::remove_file(running);
                    }
                    _ => process::exit(1),
                }
            }
            _ => process::exit(1),
        }
        process::exit(0);
    }

    fn file(name: &str) -> String {
        format!("{name}{}", env::consts::EXE_SUFFIX)
    }

    #[cfg(target_os = "macos")]
    fn agent(root: &Path) -> PathBuf {
        root.join("home/Library/LaunchAgents/dev.nestlet.nestletd.plist")
    }

    /// The `Run` key of one test, instead of the one of this user.
    #[cfg(windows)]
    fn run_key(root: &Path) -> String {
        let name = root.file_name().unwrap().to_str().unwrap();
        format!(r"Software\Nestlet\Test\{name}")
    }

    /// Set the host to start from `bin`, as `daemon install` does.
    fn write_entry(root: &Path, bin: &Path) {
        #[cfg(target_os = "macos")]
        {
            let agent = agent(root);
            fs::create_dir_all(agent.parent().unwrap()).unwrap();
            let list = format!(
                "<key>ProgramArguments</key>\n<array>\n<string>{}</string>\n</array>",
                bin.join("nestletd").display()
            );
            fs::write(agent, list).unwrap();
        }
        #[cfg(windows)]
        {
            let program = format!("\"{}\"", bin.join("nestlet-signin.exe").display());
            let added = Command::new("reg")
                .args(["add", &format!(r"HKCU\{}", run_key(root))])
                .args(["/v", "nestletd", "/t", "REG_SZ", "/d", &program, "/f"])
                .stdout(Stdio::null())
                .status()
                .unwrap();
            assert!(added.success());
        }
    }

    struct Rig {
        _temp: tempfile::TempDir,
        root: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            #[cfg(windows)]
            let _ = Command::new("reg")
                .args(["delete", &format!(r"HKCU\{}", run_key(&self.root)), "/f"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    impl Rig {
        /// The CLI under test and a `nestletd` of its version, installed as by the installer.
        fn new() -> Self {
            Self::in_directory(VERSION)
        }

        fn in_directory(directory: &str) -> Self {
            let temp = tempfile::tempdir().unwrap();
            // As the installers do, the links name paths without links.
            let root = sys::canonicalize(temp.path()).unwrap();
            let rig = Self { _temp: temp, root };
            fs::create_dir_all(rig.path("releases")).unwrap();
            // Should the CLI under test reach for the host itself, launchd has none.
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt;
                let launchctl = rig.path("path/launchctl");
                fs::create_dir_all(rig.path("path")).unwrap();
                fs::write(&launchctl, "#!/bin/sh\nexit 113\n").unwrap();
                fs::set_permissions(launchctl, fs::Permissions::from_mode(0o755)).unwrap();
            }
            rig.version(directory, VERSION);
            let version = rig.versions().join(directory).join("bin");
            let cli = env::var_os("NESTLET_TEST_CLI")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_nestlet").into());
            fs::copy(cli, version.join(file("nestlet"))).unwrap();
            fs::create_dir_all(rig.bin().parent().unwrap()).unwrap();
            #[cfg(target_os = "macos")]
            {
                fs::create_dir_all(rig.bin()).unwrap();
                for name in ["nestlet", "nestletd"] {
                    std::os::unix::fs::symlink(version.join(name), rig.bin().join(name)).unwrap();
                }
            }
            #[cfg(windows)]
            {
                let linked = Command::new("cmd")
                    .args(["/c", "mklink", "/J"])
                    .arg(rig.bin())
                    .arg(&version)
                    .stdout(Stdio::null())
                    .status()
                    .unwrap();
                assert!(linked.success());
            }
            rig
        }

        fn path(&self, name: &str) -> PathBuf {
            // Component by component: `mklink` takes no forward slashes.
            name.split('/')
                .fold(self.root.clone(), |path, part| path.join(part))
        }

        fn versions(&self) -> PathBuf {
            self.path(if cfg!(windows) {
                "local/nestlet/versions"
            } else {
                "home/.local/share/nestlet/versions"
            })
        }

        fn bin(&self) -> PathBuf {
            self.path(if cfg!(windows) {
                "local/nestlet/bin"
            } else {
                "home/.local/bin"
            })
        }

        /// A version on disk with stand-in programs.
        fn version(&self, directory: &str, version: &str) {
            stage(&self.versions().join(directory), version, Some(STATE));
        }

        fn host(&self, version: &str, running: bool) {
            write_entry(&self.root, &self.versions().join(version).join("bin"));
            if running {
                fs::write(self.path("running"), "").unwrap();
            }
        }

        fn entry(&self) -> String {
            #[cfg(target_os = "macos")]
            {
                fs::read_to_string(agent(&self.root)).unwrap_or_default()
            }
            #[cfg(windows)]
            {
                let output = Command::new("reg")
                    .args(["query", &format!(r"HKCU\{}", run_key(&self.root))])
                    .output()
                    .unwrap();
                text(&output.stdout)
            }
        }

        fn assert_host_at(&self, version: &str) {
            let part = Path::new("versions").join(version).join("bin");
            let entry = self.entry();
            assert!(entry.contains(part.to_str().unwrap()), "{entry}");
        }

        /// Publish these versions; the archive of each has a daemon with that state version.
        fn publish(&self, releases: &[(&str, Option<i64>)]) {
            let mut list = vec![serde_json::json!({
                "tag_name": "v99.9.9", "draft": true, "assets": [asset("99.9.9")]
            })];
            // Newer, without an archive for this system.
            list.push(serde_json::json!({
                "tag_name": "v99.9.8", "draft": false,
                "assets": [{"name": "nestlet-99.9.8-x86_64-linux-musl.tar.gz", "state": "uploaded"}]
            }));
            for (version, state) in releases {
                list.push(serde_json::json!({
                    "tag_name": format!("v{version}"), "draft": false, "assets": [asset(version)]
                }));
                let staged = self.path(&format!("stage-{version}"));
                stage(&staged, version, *state);
                #[cfg(target_os = "macos")]
                let mut tar = {
                    let mut tar = Command::new("/usr/bin/tar");
                    tar.arg("-czf");
                    tar
                };
                #[cfg(windows)]
                let mut tar = {
                    let system = PathBuf::from(env::var_os("SystemRoot").unwrap());
                    let mut tar = Command::new(system.join(r"System32\tar.exe"));
                    tar.args(["-a", "-cf"]);
                    tar
                };
                let packed = tar
                    .arg(self.path("releases").join(archive(version)))
                    .arg("-C")
                    .arg(&staged)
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

        fn command_of(&self, cli: PathBuf, args: &[&str]) -> Command {
            let mut command = Command::new(cli);
            command
                .arg("update")
                .args(args)
                .env_clear()
                .env("NESTLET_TEST_RELEASES", self.path("releases"))
                .env("STAND_IN_ROOT", &self.root)
                .stdin(Stdio::null());
            #[cfg(target_os = "macos")]
            command
                .env("HOME", self.path("home"))
                .env("PATH", self.path("path"));
            #[cfg(windows)]
            {
                let system = env::var_os("SystemRoot").unwrap();
                command
                    .env("PATH", Path::new(&system).join("System32"))
                    .env("SystemRoot", system)
                    .env("LOCALAPPDATA", self.path("local"))
                    .env("TEMP", &self.root)
                    .env("NESTLET_TEST_RUN_KEY", run_key(&self.root))
                    .env(
                        "NESTLET_TEST_PIPE",
                        format!(
                            r"\\.\pipe\nestlet-test-{}",
                            self.root.file_name().unwrap().to_str().unwrap()
                        ),
                    );
            }
            command
        }

        fn command(&self, args: &[&str]) -> Command {
            self.command_of(self.bin().join(file("nestlet")), args)
        }

        fn update(&self, args: &[&str]) -> Output {
            self.command(args).output().unwrap()
        }

        /// With a terminal as standard input where the user has typed `answer`.
        #[cfg(target_os = "macos")]
        fn answer(&self, answer: &str) -> Output {
            use std::{os::fd::FromRawFd, ptr::null_mut};

            let (mut master, mut slave) = (0, 0);
            // SAFETY: both descriptors are writable; the optional arguments are null.
            let opened = unsafe {
                libc::openpty(&mut master, &mut slave, null_mut(), null_mut(), null_mut())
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
            fs::read_to_string(self.path(if cfg!(windows) {
                "local/nestlet/channel"
            } else {
                "home/.local/state/nestlet/channel"
            }))
            .ok()
        }

        fn directories(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.versions())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        fn assert_directories(&self, expected: &[&str]) {
            let mut expected = expected.to_vec();
            expected.sort_unstable();
            // No success and no refusal leaves what was staged.
            assert_eq!(self.directories(), expected);
        }

        fn assert_version(&self, version: &str) {
            for name in ["nestlet", "nestletd"] {
                let output = Command::new(self.bin().join(file(name)))
                    .arg("--version")
                    .output()
                    .unwrap();
                assert_eq!(text(&output.stdout).trim(), format!("{name} {version}"));
            }
        }

        fn assert_unchanged(&self, output: &Output) {
            assert!(!output.status.success(), "{}", text(&output.stdout));
            self.assert_version(VERSION);
            self.assert_directories(&[VERSION]);
            assert!(!self.log().contains("daemon install"), "{}", self.log());
            assert_eq!(self.channel(), None);
        }
    }

    fn stage(dir: &Path, version: &str, state: Option<i64>) {
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let this = env::current_exe().unwrap();
        for name in ["nestlet", "nestletd"] {
            fs::copy(&this, bin.join(file(name))).unwrap();
        }
        let state = state.map_or("none".into(), |state| state.to_string());
        fs::write(bin.join("stand-in"), format!("{version}\n{state}")).unwrap();
        // What the `Run` entry names; never run here.
        if cfg!(windows) {
            fs::write(bin.join("nestlet-signin.exe"), "").unwrap();
        }
    }

    fn archive(version: &str) -> String {
        if cfg!(windows) {
            format!("nestlet-{version}-x86_64-windows.zip")
        } else {
            format!("nestlet-{version}-aarch64-macos.tar.gz")
        }
    }

    fn asset(version: &str) -> serde_json::Value {
        serde_json::json!({ "name": archive(version), "state": "uploaded" })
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

    fn updates_the_programs_the_host_and_keeps_the_previous_version() {
        let rig = Rig::new();
        rig.publish(&[
            ("99.0.0", Some(STATE + 1)),
            ("98.0.0", Some(STATE)),
            ("99.0.1-dev.1", Some(STATE + 1)),
        ]);
        rig.version("0.0.2", "0.0.2");
        rig.host(VERSION, true);
        let data = rig.path("home/.local/share/nestlet");
        if cfg!(target_os = "macos") {
            fs::write(data.join("completion.zsh"), "old").unwrap();
        }
        success(&rig.update(&["--yes"]));
        rig.assert_version("99.0.0");
        rig.assert_host_at("99.0.0");
        rig.assert_directories(&[VERSION, "99.0.0"]);
        assert_eq!(rig.log(), "daemon status\ndaemon install\n");
        if cfg!(target_os = "macos") {
            assert_eq!(
                fs::read_to_string(data.join("completion.zsh")).unwrap(),
                "99.0.0 zsh\n"
            );
            // A completion that was not installed is not added.
            assert!(!data.join("completion.bash").exists());
        }
    }

    fn nothing_newer_changes_nothing() {
        let rig = Rig::new();
        rig.publish(&[
            ("0.0.1", Some(STATE)),
            (VERSION, Some(STATE)),
            ("99.0.0-dev.1", Some(STATE)),
        ]);
        rig.host(VERSION, true);
        let output = rig.update(&[]);
        success(&output);
        // The crate may be at a development version, which `stable` does not offer: it is then ahead.
        assert!(text(&output.stdout).contains("up to date"));
        rig.assert_version(VERSION);
        rig.assert_directories(&[VERSION]);
        assert_eq!(rig.log(), "");
    }

    fn without_a_host_only_the_programs_change() {
        let rig = Rig::new();
        rig.publish(&[("99.0.0-dev.1", Some(STATE))]);
        success(&rig.update(&["--channel", "dev"]));
        rig.assert_version("99.0.0-dev.1");
        assert_eq!(rig.channel().as_deref(), Some("dev\n"));
        assert_eq!(rig.log(), "");
        assert!(!rig.entry().contains("nestlet"));
    }

    fn a_bad_release_changes_nothing() {
        let rig = Rig::new();
        rig.publish(&[("99.0.0", Some(STATE))]);
        rig.host(VERSION, true);
        let release = rig.path("releases").join(archive("99.0.0"));
        fs::remove_file(&release).unwrap();
        rig.assert_unchanged(&rig.update(&["--channel", "dev", "--yes"]));
        fs::write(&release, "not an archive").unwrap();
        rig.assert_unchanged(&rig.update(&["--yes"]));
    }

    fn a_refused_question_changes_nothing() {
        let rig = Rig::new();
        rig.publish(&[("99.0.0", Some(STATE))]);
        rig.host(VERSION, true);
        let output = rig.update(&[]);
        rig.assert_unchanged(&output);
        assert!(text(&output.stderr).contains("--yes"));
        #[cfg(target_os = "macos")]
        {
            for answer in ["n\n", "\n"] {
                let output = rig.answer(answer);
                rig.assert_unchanged(&output);
                assert!(text(&output.stderr).contains("Nothing changed"));
            }
            success(&rig.answer("y\n"));
            rig.assert_version("99.0.0");
        }
    }

    fn a_stopped_host_ends_stopped() {
        let rig = Rig::new();
        rig.publish(&[("99.0.0", Some(STATE))]);
        rig.host(VERSION, false);
        success(&rig.update(&[]));
        rig.assert_version("99.0.0");
        rig.assert_host_at("99.0.0");
        assert_eq!(rig.log(), "daemon status\ndaemon install\ndaemon stop\n");
        assert!(!rig.path("running").exists());
    }

    fn a_second_run_finishes_the_host() {
        // The host was not updated: it keeps its version, and so do the others.
        let rig = Rig::new();
        rig.publish(&[("99.0.0", Some(STATE))]);
        rig.version("0.0.2", "0.0.2");
        rig.host(VERSION, true);
        fs::write(rig.path("refuse"), "").unwrap();
        let output = rig.update(&["--yes"]);
        assert!(!output.status.success());
        assert!(text(&output.stderr).contains("run `nestlet daemon install`"));
        rig.assert_version("99.0.0");
        rig.assert_host_at(VERSION);
        rig.assert_directories(&[VERSION, "0.0.2", "99.0.0"]);

        // What the CLI under test sees after that: it is current and the host is not. Its own
        // directory has another name, so that the one of its version has a stand-in to call.
        let rig = Rig::in_directory("running");
        rig.publish(&[(VERSION, Some(STATE))]);
        for version in [VERSION, "0.0.1", "0.0.0"] {
            rig.version(version, version);
        }
        rig.host("0.0.1", true);
        // `dev`: the crate may be at a development version, which `stable` does not offer.
        let output = rig.update(&["--channel", "dev"]);
        assert!(!output.status.success());
        assert!(text(&output.stderr).contains("--yes"));
        success(&rig.update(&["--channel", "dev", "--yes"]));
        rig.assert_host_at(VERSION);
        rig.assert_directories(&["running", VERSION, "0.0.1"]);
        assert!(text(&rig.update(&[]).stdout).contains("up to date"));
    }

    fn a_lower_state_database_is_refused() {
        for offered in [Some(STATE - 1), None] {
            let rig = Rig::new();
            rig.publish(&[("0.0.1", offered)]);
            rig.host(VERSION, true);
            let output = rig.update(&["--channel", "stable", "--yes"]);
            rig.assert_unchanged(&output);
            let failure = text(&output.stderr);
            assert!(
                failure.contains("0.0.1") && failure.contains("nothing changed"),
                "{failure}"
            );
        }
    }

    fn another_layout_is_refused_naming_the_installer() {
        let rig = Rig::new();
        rig.publish(&[("99.0.0", Some(STATE))]);
        let elsewhere = rig.path("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let cli = elsewhere.join(file("nestlet"));
        fs::copy(rig.bin().join(file("nestlet")), &cli).unwrap();
        let output = rig.command_of(cli, &["--yes"]).output().unwrap();
        rig.assert_unchanged(&output);
        let installer = if cfg!(windows) {
            "install.ps1"
        } else {
            "install.sh"
        };
        assert!(text(&output.stderr).contains(installer));
    }

    fn a_branch_is_refused_naming_the_system() {
        let rig = Rig::new();
        rig.publish(&[("99.0.0", Some(STATE))]);
        let output = rig.update(&["--branch", "feat/x", "--yes"]);
        rig.assert_unchanged(&output);
        let system = if cfg!(windows) { "Windows" } else { "macOS" };
        assert!(text(&output.stderr).contains(system));
        let help = rig.update(&["--help"]);
        success(&help);
        let help = text(&help.stdout);
        assert!(help.contains("--channel") && !help.contains("--branch"));
    }
}
