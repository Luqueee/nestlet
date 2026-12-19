//! `nestlet setup`: check the machine, install the guest assets and the systemd user units.
//!
//! No root and idempotent. Everything it can do it does; what is still missing is reported with
//! the usual remedy and the exit status is nonzero.

use std::{
    env,
    error::Error,
    fs, io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use super::assets::{self, Manifest, Outcome, Source};
use crate::{host::tool, install};

const SOCKET_UNIT: &str = "nestlet.socket";
const SERVICE_UNIT: &str = "nestlet.service";

#[derive(Debug, PartialEq)]
pub(super) struct Options {
    /// Install from this directory instead of downloading.
    pub assets: Option<PathBuf>,
    /// Leave systemd alone.
    pub no_units: bool,
    /// Run `loginctl enable-linger` so the user service survives logout.
    pub linger: bool,
}

fn socket_unit() -> &'static str {
    "[Unit]\n\
     Description=Nestlet host socket\n\
     \n\
     [Socket]\n\
     ListenStream=%t/nestlet/host.sock\n\
     DirectoryMode=0700\n\
     SocketMode=0600\n\
     \n\
     [Install]\n\
     WantedBy=sockets.target\n"
}

/// `path` as one systemd command word: quoted, with the characters systemd expands escaped.
fn exec_word(path: &Path) -> io::Result<String> {
    let text = path
        .to_str()
        .filter(|text| !text.contains(['\n', '\0']))
        .ok_or_else(|| io::Error::other("the nestlet-host path is not usable in a unit file"))?;
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    Ok(format!("\"{escaped}\""))
}

fn service_unit(host: &Path) -> io::Result<String> {
    Ok(format!(
        "[Unit]\n\
         Description=Nestlet host\n\
         Requires={SOCKET_UNIT}\n\
         After={SOCKET_UNIT}\n\
         \n\
         [Service]\n\
         ExecStart={}\n\
         KillMode=mixed\n\
         TimeoutStopSec={}\n",
        exec_word(host)?,
        // The host destroys its machines within its bound (SIGTERM goes to it alone); the
        // margin covers the kill it does itself after that. Past this systemd kills the cgroup.
        crate::host_grpc::SHUTDOWN_BOUND.as_secs() + 20
    ))
}

/// The `nestlet-host` next to this binary, else the first on `PATH`.
fn find_host() -> io::Result<PathBuf> {
    if let Some(beside) = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("nestlet-host")))
        .filter(|path| path.is_file())
    {
        return Ok(beside);
    }
    tool("nestlet-host", None).map_err(|_| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "nestlet-host is neither next to nestlet nor on PATH; install it, or use --no-units",
        )
    })
}

/// Write `text` to `path` unless it already holds it, through a temporary file.
fn write_unit(path: &Path, text: &str) -> io::Result<bool> {
    if fs::read_to_string(path).is_ok_and(|current| current == text) {
        return Ok(false);
    }
    let temporary = path.with_extension("tmp");
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&temporary)
        .and_then(|mut file| io::Write::write_all(&mut file, text.as_bytes()))?;
    fs::rename(&temporary, path)?;
    Ok(true)
}

fn systemctl(args: &[&str]) -> io::Result<()> {
    let output = Command::new("systemctl").arg("--user").args(args).output().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                "systemctl not found: this system has no systemd; use --no-units and run `nestlet-host` in a terminal",
            )
        } else {
            error
        }
    })?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "systemctl --user {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// Install both units under `config_home` and enable the socket. Returns the unit directory.
fn install_units(config_home: &Path, host: &Path) -> io::Result<PathBuf> {
    let dir = config_home.join("systemd/user");
    fs::create_dir_all(&dir)?;
    write_unit(&dir.join(SOCKET_UNIT), socket_unit())?;
    write_unit(&dir.join(SERVICE_UNIT), &service_unit(host)?)?;
    systemctl(&["daemon-reload"])?;
    // A host that failed before setup was finished (e.g. no OVMF) leaves the units rate-limited.
    // Only failed units: `reset-failed` errors on a unit systemd has not loaded yet (a first setup).
    for unit in [SOCKET_UNIT, SERVICE_UNIT] {
        let failed = Command::new("systemctl")
            .args(["--user", "is-failed", "--quiet", unit])
            .status()?
            .success();
        if failed {
            systemctl(&["reset-failed", unit])?;
        }
    }
    systemctl(&["enable", "--now", SOCKET_UNIT])?;
    Ok(dir)
}

/// Why `/dev/kvm` is unusable, with the usual remedy.
fn check_kvm(device: &Path) -> Result<(), String> {
    match fs::OpenOptions::new().read(true).write(true).open(device) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(format!(
            "{} is missing: enable hardware virtualization in the firmware setup and load the `kvm_intel` or `kvm_amd` module",
            device.display()
        )),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Err(format!(
            "no read/write access to {}: add your user to the `kvm` group (`sudo usermod -aG kvm $USER`) and log in again",
            device.display()
        )),
        Err(error) => Err(format!("cannot open {}: {error}", device.display())),
    }
}

fn lingering() -> bool {
    env::var("USER")
        .or_else(|_| env::var("LOGNAME"))
        .is_ok_and(|user| Path::new("/var/lib/systemd/linger").join(user).exists())
}

/// Enable lingering for the current user; polkit decides whether that needs privileges.
fn enable_linger() -> Result<(), String> {
    let manual =
        "run `loginctl enable-linger` yourself (it may need `sudo loginctl enable-linger $USER`)";
    match std::process::Command::new("loginctl")
        .arg("enable-linger")
        .output()
    {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(format!(
            "`loginctl enable-linger` failed ({}): {}; {manual}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(error) => Err(format!("cannot run `loginctl`: {error}; {manual}")),
    }
}

pub(super) async fn run(options: Options) -> Result<u8, Box<dyn Error>> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err(io::Error::other("nestlet setup supports Linux x86-64 only").into());
    }
    let manifest = Manifest::embedded()?;
    println!("nestlet setup (nestlet {})", manifest.version());
    let mut missing: Vec<String> = Vec::new();

    match check_kvm(Path::new("/dev/kvm")) {
        Ok(()) => println!("ok       /dev/kvm is readable and writable"),
        Err(problem) => missing.push(problem),
    }
    match install::find_firmware() {
        Ok((code, _)) => println!("ok       OVMF firmware: {}", code.display()),
        Err(_) => missing.push(
            "OVMF firmware not found: install the `edk2-ovmf` (Arch, Fedora) or `ovmf` (Debian, Ubuntu) package; if it lives elsewhere, set `firmware` in host.json".into(),
        ),
    }
    for (name, package) in [
        (
            "qemu-system-x86_64",
            "QEMU (`qemu-system-x86`, `qemu-full`)",
        ),
        ("qemu-img", "QEMU's disk tools (`qemu-utils`, `qemu-img`)"),
        ("mkfs.ext4", "`e2fsprogs`"),
    ] {
        match tool(name, None) {
            Ok(path) => println!("ok       {name}: {}", path.display()),
            Err(_) => missing.push(format!(
                "{name} is not on PATH (or /usr/sbin, /sbin): install {package}"
            )),
        }
    }

    // Optional: only a machine that asks for NAT (`nestlet run --network`) needs it.
    match tool("passt", None) {
        Ok(path) => println!("ok       passt: {}", path.display()),
        Err(_) => println!(
            "warning  passt is not on PATH (or /usr/sbin, /sbin): `--network` machines are refused until you install the `passt` package"
        ),
    }

    let data_home = install::data_home()?;
    let source = match &options.assets {
        Some(dir) => Source::Directory(dir),
        None => Source::Download,
    };
    let target = install::guest_dir(&data_home);
    match assets::install(&manifest, &data_home, source).await? {
        Outcome::Current => println!(
            "ok       guest assets already installed: {}",
            target.display()
        ),
        Outcome::Installed { verified: true } => {
            println!(
                "ok       guest assets installed and verified: {}",
                target.display()
            );
        }
        Outcome::Installed { verified: false } => println!(
            "ok       guest assets installed from {}: UNVERIFIED, this build has no published digests to check them against: {}",
            options
                .assets
                .as_deref()
                .unwrap_or(Path::new("?"))
                .display(),
            target.display()
        ),
    }

    if options.no_units {
        println!("skipped  systemd user units (--no-units): run `nestlet-host` in a terminal");
    } else {
        let host = find_host()?;
        let dir = install_units(&install::config_home()?, &host)?;
        println!(
            "ok       systemd user units installed in {} and {SOCKET_UNIT} enabled and started",
            dir.display()
        );
        if !options.linger && !lingering() {
            println!(
                "note     the user service stops when you log out: run `nestlet setup --linger` (or `loginctl enable-linger`) to keep it running"
            );
        }
    }
    if options.linger {
        match enable_linger() {
            Ok(()) => {
                println!("ok       linger enabled: the user service keeps running after logout")
            }
            Err(problem) => missing.push(problem),
        }
    }

    if missing.is_empty() {
        println!("nestlet setup done: `nestlet run -it alpine /bin/sh`");
        return Ok(0);
    }
    for problem in &missing {
        eprintln!("missing  {problem}");
    }
    eprintln!(
        "nestlet setup incomplete: {} prerequisite(s) missing",
        missing.len()
    );
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_have_the_documented_text() {
        assert_eq!(
            socket_unit(),
            "[Unit]\nDescription=Nestlet host socket\n\n[Socket]\nListenStream=%t/nestlet/host.sock\nDirectoryMode=0700\nSocketMode=0600\n\n[Install]\nWantedBy=sockets.target\n"
        );
        assert_eq!(
            service_unit(Path::new("/opt/nest let/nestlet-host")).unwrap(),
            "[Unit]\nDescription=Nestlet host\nRequires=nestlet.socket\nAfter=nestlet.socket\n\n[Service]\nExecStart=\"/opt/nest let/nestlet-host\"\nKillMode=mixed\nTimeoutStopSec=60\n"
        );
    }

    #[test]
    fn exec_paths_escape_what_systemd_expands() {
        assert_eq!(exec_word(Path::new("/a/b")).unwrap(), "\"/a/b\"");
        assert_eq!(
            exec_word(Path::new("/a%b/$c/\"d\"\\e")).unwrap(),
            "\"/a%%b/$$c/\\\"d\\\"\\\\e\""
        );
        assert!(exec_word(Path::new("/a\nb")).is_err());
    }

    #[test]
    fn a_unit_is_rewritten_only_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nestlet.socket");
        assert!(write_unit(&path, "one").unwrap());
        assert!(!write_unit(&path, "one").unwrap());
        assert!(write_unit(&path, "two").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert!(!dir.path().join("nestlet.tmp").exists());
    }

    #[test]
    fn kvm_failures_name_the_cause_and_the_remedy() {
        let dir = tempfile::tempdir().unwrap();
        let missing = check_kvm(&dir.path().join("kvm")).unwrap_err();
        assert!(
            missing.contains("is missing") && missing.contains("kvm_intel"),
            "{missing}"
        );
        check_kvm(&dir.path().join("plain")).unwrap_err();
        fs::write(dir.path().join("plain"), "").unwrap();
        check_kvm(&dir.path().join("plain")).unwrap();
        let unreadable = dir.path().join("locked");
        fs::write(&unreadable, "").unwrap();
        fs::set_permissions(
            &unreadable,
            std::os::unix::fs::PermissionsExt::from_mode(0o000),
        )
        .unwrap();
        if rustix::process::geteuid().as_raw() != 0 {
            let denied = check_kvm(&unreadable).unwrap_err();
            assert!(denied.contains("`kvm` group"), "{denied}");
        }
    }
}
