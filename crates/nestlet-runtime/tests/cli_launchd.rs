//! Exercise `nestlet daemon` of macOS with a stand-in for launchctl.
#![cfg(target_os = "macos")]

use std::{
    fs,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::PathBuf,
    process::{Command, Output},
};

use sha2::{Digest, Sha256};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const GUEST_FILES: [&str; 4] = ["kernel", "initramfs.cpio.gz", "boot.raw", "blank.raw"];

/// A home directory with an unpacked archive, whose programs but `nestlet` do nothing.
struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let rig = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for name in ["nestletd", "nestlet-net", "nestlet-vz-helper", "mke2fs"] {
            rig.script(&format!("bin/{name}"), "exit 1");
        }
        fs::copy(env!("CARGO_BIN_EXE_nestlet"), rig.path("bin/nestlet")).unwrap();
        let guest = format!("share/nestlet/guest/{VERSION}");
        for name in GUEST_FILES {
            rig.file(&format!("{guest}/{name}"), "x");
        }
        let files = GUEST_FILES.map(|name| {
            // A disk is hashed by blocks, each after its index.
            let index = if name.ends_with(".raw") { 8 } else { 0 };
            let digest = Sha256::new()
                .chain_update(&[0; 8][..index])
                .chain_update("x")
                .finalize();
            let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            serde_json::json!({ "name": name, "size": 1, "sha256": digest })
        });
        let manifest = serde_json::json!({
            "version": VERSION,
            "base_url": "http://127.0.0.1:1/",
            "files": [],
            "aarch64_files": files,
        });
        rig.file("manifest.json", &manifest.to_string());
        rig.script(
            "path/launchctl",
            r#"
echo "$*" >> "$HOME/launchctl.log"
case "$1" in
print) [ -e "$HOME/loaded" ] || exit 113 ;;
bootout) rm "$HOME/loaded" ;;
bootstrap)
    touch "$HOME/loaded"
    [ ! -e "$HOME/cause" ] || cp "$HOME/cause" "$HOME/.local/state/nestlet/run/host.error" ;;
esac
"#,
        );
        rig
    }

    /// Below a name that a property list must escape.
    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join("a&b").join(name)
    }

    fn file(&self, name: &str, content: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn script(&self, name: &str, body: &str) {
        self.file(name, &format!("#!/bin/sh\n{body}\n"));
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn daemon(&self, args: &[&str]) -> Output {
        Command::new(self.path("bin/nestlet"))
            .arg("daemon")
            .args(args)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/bin:/usr/bin", self.path("path").display()),
            )
            .env("HOME", self.path(""))
            .env("NESTLET_TEST_GUEST_MANIFEST", self.path("manifest.json"))
            .output()
            .unwrap()
    }

    /// What answers at the socket of the host.
    fn host(&self) -> UnixListener {
        let run = self.path(".local/state/nestlet/run");
        fs::create_dir_all(&run).unwrap();
        UnixListener::bind(run.join("host.sock")).unwrap()
    }

    fn asked(&self) -> Vec<String> {
        fs::read_to_string(self.path("launchctl.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split(' ').next())
            .map(str::to_owned)
            .collect()
    }

    fn agent(&self) -> PathBuf {
        self.path("Library/LaunchAgents/dev.nestlet.nestletd.plist")
    }
}

fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn an_installed_host_is_an_agent_of_this_version_that_answers() {
    let rig = Rig::new();
    let _host = rig.host();
    let said = stdout(&rig.daemon(&["install", "--user"]));
    let socket = rig.path(".local/state/nestlet/run/host.sock");
    assert!(said.contains(&socket.display().to_string()), "{said}");
    assert_eq!(rig.asked(), ["print", "enable", "bootstrap"]);

    let value = |key: &str| {
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(rig.agent())
            .output()
            .unwrap();
        stdout(&output).trim().to_owned()
    };
    let program = fs::canonicalize(rig.path("bin/nestletd")).unwrap();
    assert_eq!(value("ProgramArguments.0"), program.to_str().unwrap());
    assert_eq!(value("Label"), "dev.nestlet.nestletd");
    assert_eq!(value("KeepAlive.SuccessfulExit"), "false");
    let log = rig.path(".local/state/nestlet/nestletd.log");
    assert_eq!(value("StandardErrorPath"), log.to_str().unwrap());

    assert!(stdout(&rig.daemon(&["status"])).contains("RUNNING"));
    // An installation over a running host ends it before the new one starts.
    stdout(&rig.daemon(&["install"]));
    let asked = rig.asked();
    let ended = asked.iter().position(|verb| verb == "bootout").unwrap();
    assert!(
        asked[ended..].contains(&"bootstrap".to_owned()),
        "{asked:?}"
    );

    stdout(&rig.daemon(&["stop"]));
    assert!(stdout(&rig.daemon(&["status"])).contains("STOPPED"));
    stdout(&rig.daemon(&["start"]));
    assert!(stdout(&rig.daemon(&["status"])).contains("RUNNING"));
}

#[test]
fn a_host_that_does_not_start_fails_with_its_cause() {
    let rig = Rig::new();
    rig.file("cause", "the disk is full");
    let said = stderr(&rig.daemon(&["install"]));
    assert!(said.contains("the disk is full"), "{said}");
    // launchd has the agent, which is not the same as a host that runs.
    let said = stderr(&rig.daemon(&["status"]));
    assert!(said.contains("the disk is full"), "{said}");
}

#[test]
fn what_macos_lacks_is_refused_before_launchd_is_asked() {
    let rig = Rig::new();
    for (args, reason) in [
        (["install", "--linger"].as_slice(), "not available on macOS"),
        (&["install", "--assets", "/tmp"], "not available on macOS"),
        (&["start"], "nestlet daemon install"),
    ] {
        let said = stderr(&rig.daemon(args));
        assert!(said.contains(reason), "{args:?}: {said}");
    }
    stdout(&rig.daemon(&["install", "--no-units"]));
    rig.file(&format!("share/nestlet/guest/{VERSION}/kernel"), "y");
    let said = stderr(&rig.daemon(&["install"]));
    assert!(said.contains("run the installer again"), "{said}");
    assert_eq!(rig.asked(), Vec::<String>::new());
    assert!(!rig.agent().exists());
}
