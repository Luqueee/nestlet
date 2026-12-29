//! Where a host finds its guest assets and state: the standard paths of the install layout.
//!
//! No option names an asset path; the rig and tests lay a prepared guest out like an install and
//! point `XDG_DATA_HOME` at it.

use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use nestlet_vmm::sys::{self, PrivateFile};

/// The guest assets are versioned with the host that uses them.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The branch and commit of a build of `branch-build.yml`; a published version has none.
pub const BRANCH_BUILD: Option<(&str, &str)> = match (
    option_env!("NESTLET_BUILD_BRANCH"),
    option_env!("NESTLET_BUILD_COMMIT"),
) {
    (Some(branch), Some(commit)) => Some((branch, commit)),
    _ => None,
};

/// What `--version` prints: [`VERSION`], and `+` with the start of the commit in a branch build.
pub fn build_version() -> String {
    match BRANCH_BUILD {
        Some((_, commit)) => format!("{VERSION}+{commit:.8}"),
        None => VERSION.to_owned(),
    }
}
/// Linux kernel image of the controlled guest.
pub const KERNEL: &str = "kernel";
/// Controlled guest initramfs holding the agent and the preparation helper.
pub const INITRAMFS: &str = "initramfs.cpio.gz";
/// Read-only image the guest boots from: qcow2, or raw for Virtualization.framework.
pub const BOOT_IMAGE: &str = if cfg!(target_os = "macos") {
    "boot.raw"
} else {
    "boot.qcow2"
};
/// Standalone image of the same format holding an empty ext4 filesystem.
pub const BLANK_DISK: &str = if cfg!(target_os = "macos") {
    "blank.raw"
} else {
    "blank.qcow2"
};
/// Firmware of the direct boots of a Linux host. Not part of an aarch64 guest.
pub const DIRECT_FIRMWARE: &str = "qboot.rom";
/// The files of one `guest/<version>/` directory.
pub const GUEST_FILES: &[&str] = if cfg!(target_os = "macos") {
    &[KERNEL, INITRAMFS, BOOT_IMAGE, BLANK_DISK]
} else {
    &[KERNEL, INITRAMFS, BOOT_IMAGE, BLANK_DISK, DIRECT_FIRMWARE]
};

/// Socket of a system host: a directory of root's with mode 0755, the socket with mode 0666.
pub const SYSTEM_SOCKET: &str = "/run/nestlet/host.sock";
/// State of a system host (store, cache, database), mode 0700.
pub const SYSTEM_STATE: &str = "/var/lib/nestlet";
/// The only configuration file a system host reads.
pub const SYSTEM_CONFIG: &str = "/etc/nestlet/host.json";
/// The root-owned copy of `nestletd` that the system units run.
pub const SYSTEM_HOST_BINARY: &str = "/usr/local/libexec/nestlet/nestletd";

/// Whether this process is a system host (`nestletd --system`); false for user hosts and
/// for every client.
static SYSTEM: AtomicBool = AtomicBool::new(false);

/// Make this process a system host. A system host runs as root and ignores `XDG_*` and `HOME`.
#[cfg(target_os = "linux")]
pub fn enter_system_mode() -> io::Result<()> {
    if sys::user_id() != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "a system host must run as root (run `nestlet daemon install`, or use `nestlet daemon install --user`)",
        ));
    }
    SYSTEM.store(true, Ordering::SeqCst);
    Ok(())
}

pub(crate) fn is_system() -> bool {
    SYSTEM.load(Ordering::SeqCst)
}

/// Whether `nestlet daemon start` or `nestlet-signin.exe` started this host: nobody reads its
/// terminal, so it records why it failed.
#[cfg(windows)]
static STARTED_UNSEEN: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
pub fn enter_signin_mode() {
    STARTED_UNSEEN.store(true, Ordering::SeqCst);
}

#[cfg(windows)]
pub(crate) fn is_signin() -> bool {
    STARTED_UNSEEN.load(Ordering::SeqCst)
}

/// The NUL-terminated name of the event that ends the host of process `pid`. `Global\`, so that an
/// ssh session reaches a host of the desktop session; events need no privilege there.
#[cfg(windows)]
pub(crate) fn stop_event(pid: u32) -> Vec<u16> {
    format!(r"Global\nestletd-stop-{pid}")
        .encode_utf16()
        .chain([0])
        .collect()
}

/// `/var/lib/nestlet/guest/<VERSION>`: where system daemon installation places the guest assets.
pub fn system_guest_dir() -> PathBuf {
    Path::new(SYSTEM_STATE).join("guest").join(VERSION)
}

/// Programs of an engine's `bin/`; `mkfs.ext4` is a copy of `mke2fs` (a package cannot carry links).
const ENGINE_PROGRAMS: [&str; 6] = [
    "qemu-system-x86_64",
    "qemu-img",
    "passt",
    "virtiofsd",
    "mkfs.ext4",
    "debugfs",
];
/// The option ROMs QEMU loads from `share/qemu` next to its `bin/`.
const ENGINE_QEMU_DATA: [&str; 4] = [
    "bios-256k.bin",
    "kvmvapic.bin",
    "linuxboot_dma.bin",
    "efi-virtio.rom",
];
/// The OVMF code and variable template in an engine's `firmware/`.
const ENGINE_FIRMWARE: [&str; 2] = ["OVMF_CODE.fd", "OVMF_VARS.fd"];

/// The engine directory (`--engine DIR`, which sets `NESTLET_ENGINE`): when set, programs, firmware
/// and guest assets come from it and from nowhere else.
pub(crate) fn engine() -> Option<PathBuf> {
    non_empty(env::var_os("NESTLET_ENGINE")).map(PathBuf::from)
}

/// The label of the launch agent that runs the host of a macOS user.
#[cfg(target_os = "macos")]
pub(crate) const LAUNCH_AGENT: &str = "dev.nestlet.nestletd";

/// The programs that the archive of this system has next to `nestlet`.
#[cfg(target_os = "macos")]
const ARCHIVE_PROGRAMS: [&str; 4] = ["nestletd", "nestlet-net", "nestlet-vz-helper", "mke2fs"];
#[cfg(windows)]
const ARCHIVE_PROGRAMS: [&str; 6] = [
    "nestletd",
    "nestlet-signin",
    "nestlet-net",
    "qemu-system-x86_64",
    "qemu-img",
    "mke2fs",
];

/// `name` next to this program, once the links to it are followed: where a host that comes in an
/// archive has every program of its version, and the only place it takes them from.
#[cfg(not(target_os = "linux"))]
pub(crate) fn beside(name: &str) -> io::Result<PathBuf> {
    let name = format!("{name}{}", env::consts::EXE_SUFFIX);
    Ok(sys::canonicalize(&env::current_exe()?)?.with_file_name(name))
}

/// The files QEMU loads by name, in the archive that holds this program.
#[cfg(windows)]
pub(crate) fn qemu_data() -> io::Result<PathBuf> {
    let program = beside("nestletd")?;
    let prefix = program.parent().and_then(Path::parent);
    Ok(prefix
        .ok_or_else(|| io::Error::other("nestletd is not in the directory of an archive"))?
        .join("share")
        .join("qemu"))
}

/// Refuse a host whose archive is not whole and of this version.
#[cfg(not(target_os = "linux"))]
fn check_archive() -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if env::consts::ARCH != "aarch64" {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "nestletd needs a Mac with Apple Silicon, not {}",
                env::consts::ARCH
            ),
        ));
    }
    let missing = |file: &Path| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is missing: run the installer again", file.display()),
        )
    };
    for name in ARCHIVE_PROGRAMS {
        let program = beside(name)?;
        if !fs::metadata(&program).is_ok_and(|meta| sys::is_executable(&meta)) {
            return Err(missing(&program));
        }
    }
    #[cfg(windows)]
    for name in ENGINE_QEMU_DATA {
        let file = qemu_data()?.join(name);
        if !file.is_file() {
            return Err(missing(&file));
        }
    }
    let guest = guest_assets()?;
    crate::cli::assets::verify_dir(guest.kernel.parent().expect("an asset has a directory"))
        .map_err(|error| io::Error::new(error.kind(), format!("{error}: run the installer again")))
}

/// Refuse an engine that is not a complete directory of this version, before anything runs from it.
/// Outside Linux the archive that holds this program is held to the same.
pub(crate) fn check_engine() -> io::Result<()> {
    let Some(dir) = engine() else {
        #[cfg(not(target_os = "linux"))]
        return check_archive();
        #[cfg(target_os = "linux")]
        return Ok(());
    };
    check_engine_dir(&dir)?;
    crate::cli::assets::verify_dir(&dir.join("guest")).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("engine {}: {error}", dir.display()),
        )
    })
}

fn check_engine_dir(dir: &Path) -> io::Result<()> {
    let wrong = |what: String| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("engine {}: {what}", dir.display()),
        )
    };
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(wrong("not an absolute directory".into()));
    }
    let missing = |sub: &str, name: &str| wrong(format!("{sub}/{name} is missing"));
    for name in ENGINE_PROGRAMS {
        let file = dir.join("bin").join(name);
        if !fs::metadata(&file).is_ok_and(|m| sys::is_executable(&m)) {
            return Err(missing("bin", name));
        }
    }
    for name in ENGINE_FIRMWARE {
        if !dir.join("firmware").join(name).is_file() {
            return Err(missing("firmware", name));
        }
    }
    for name in ENGINE_QEMU_DATA {
        if !dir.join("share/qemu").join(name).is_file() {
            return Err(missing("share/qemu", name));
        }
    }
    for name in GUEST_FILES {
        if !dir.join("guest").join(name).is_file() {
            return Err(missing("guest", name));
        }
    }
    Ok(())
}

/// `<data_home>/nestlet/guest/<VERSION>`: the user install location under `data_home`.
pub fn guest_dir(data_home: &Path) -> PathBuf {
    data_home.join("nestlet/guest").join(VERSION)
}

/// Resolved guest asset files.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GuestAssets {
    pub kernel: PathBuf,
    pub initramfs: PathBuf,
    pub boot_image: PathBuf,
    pub blank_disk: PathBuf,
    /// Only on Linux; see [`DIRECT_FIRMWARE`].
    pub firmware: Option<PathBuf>,
}

fn non_empty(value: Option<OsString>) -> Option<OsString> {
    value.filter(|value| !value.is_empty())
}

/// `$VAR` when it is set and absolute, else `$HOME/<home_suffix>`.
fn base(
    var: Option<OsString>,
    home: Option<OsString>,
    name: &str,
    home_suffix: &str,
) -> io::Result<PathBuf> {
    match (non_empty(var), non_empty(home)) {
        (Some(var), _) if Path::new(&var).is_absolute() => Ok(var.into()),
        (_, Some(home)) => Ok(PathBuf::from(home).join(home_suffix)),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("cannot locate {name}: set it to an absolute path or set HOME"),
        )),
    }
}

#[cfg(unix)]
fn xdg(name: &str, home_suffix: &str) -> io::Result<PathBuf> {
    base(env::var_os(name), env::var_os("HOME"), name, home_suffix)
}

/// Windows keeps what a program stores for one user in one place.
#[cfg(windows)]
fn xdg(_: &str, _: &str) -> io::Result<PathBuf> {
    base(env::var_os("LOCALAPPDATA"), None, "LOCALAPPDATA", "")
}

#[cfg(target_os = "linux")]
pub(crate) fn data_home() -> io::Result<PathBuf> {
    xdg("XDG_DATA_HOME", ".local/share")
}

pub(crate) fn config_home() -> io::Result<PathBuf> {
    xdg("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_STATE_HOME/nestlet`, where the store and the cache live by default.
pub(crate) fn state_dir() -> io::Result<PathBuf> {
    if is_system() {
        return Ok(SYSTEM_STATE.into());
    }
    Ok(xdg("XDG_STATE_HOME", ".local/state")?.join("nestlet"))
}

/// `$XDG_RUNTIME_DIR/nestlet/host.sock`. macOS has no such directory unless the user sets one: there
/// the default is `run/host.sock` in the state directory.
#[cfg(unix)]
pub(crate) fn default_socket() -> io::Result<PathBuf> {
    if is_system() {
        return Ok(SYSTEM_SOCKET.into());
    }
    match non_empty(env::var_os("XDG_RUNTIME_DIR")).map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => Ok(dir.join("nestlet/host.sock")),
        _ if cfg!(target_os = "macos") => Ok(state_dir()?.join("run/host.sock")),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "cannot locate the host socket: XDG_RUNTIME_DIR is not set; set it, or name the socket (`--host` or NESTLET_HOST for the CLI, `socket` in the host configuration for a host)",
        )),
    }
}

/// The named pipe of the host of this user.
#[cfg(windows)]
pub(crate) fn default_socket() -> io::Result<PathBuf> {
    // The tests give each of their hosts a pipe of its own.
    #[cfg(debug_assertions)]
    if let Some(name) = non_empty(env::var_os("NESTLET_TEST_PIPE")) {
        return Ok(name.into());
    }
    crate::pipe::default_name()
}

/// Where a system host's passt processes keep their sockets: AppArmor's profile of passt (Debian,
/// Ubuntu) lets it create files under `/tmp` and nowhere in the store. A directory of this host's
/// own, root's and private; one a user could have made first is refused.
#[cfg(target_os = "linux")]
pub(crate) fn private_passt_dir() -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let dir = PathBuf::from(format!("/tmp/nestlet-passt-{}", std::process::id()));
    match sys::create_private_dir(&dir) {
        Ok(()) => Ok(dir),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(&dir)?;
            if meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o7777 == 0o700 {
                Ok(dir)
            } else {
                Err(io::Error::other(format!(
                    "{} exists and is not a private directory of root's",
                    dir.display()
                )))
            }
        }
        Err(error) => Err(error),
    }
}

/// Longest cause a host leaves in [`start_error_file`].
const START_ERROR_MAX: usize = 4096;

/// Where a host started by the system leaves the error it exited with: it has no terminal, and the
/// CLI that activated it only sees the connection close. Next to the socket, in its private dir.
#[cfg(unix)]
pub(crate) fn start_error_file(socket: &Path) -> PathBuf {
    socket.with_file_name("host.error")
}

/// Where a host started at sign-in leaves the error it exited with. A pipe is in no directory.
#[cfg(windows)]
pub(crate) fn start_error_file(_: &Path) -> PathBuf {
    state_dir()
        .map(|dir| dir.join("host.error"))
        .unwrap_or_default()
}

/// Record `cause` at `path` (mode 0600, replaced atomically).
pub(crate) fn write_start_error(path: &Path, cause: &str) -> io::Result<()> {
    let mut end = cause.len().min(START_ERROR_MAX);
    while !cause.is_char_boundary(end) {
        end -= 1;
    }
    let temporary = path.with_extension("error.tmp");
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .private()
        .open(&temporary)
        .and_then(|mut file| io::Write::write_all(&mut file, &cause.as_bytes()[..end]))?;
    fs::rename(&temporary, path)
}

/// The cause at `path`, if it is a small regular file of this user.
pub(crate) fn read_start_error(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    #[cfg(unix)]
    let mine = std::os::unix::fs::MetadataExt::uid(&meta) == sys::user_id();
    // A host does not start in a directory that another user can write to.
    #[cfg(windows)]
    let mine = true;
    if !meta.is_file() || !mine || meta.len() > START_ERROR_MAX as u64 {
        return None;
    }
    let cause = fs::read_to_string(path).ok()?;
    Some(cause.trim().to_owned()).filter(|cause| !cause.is_empty())
}

/// Where guest assets are looked up, in order: the user data dir, then `share` next to the binary.
fn guest_dirs(data_home: io::Result<PathBuf>, exe: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<_> = data_home.iter().map(|home| guest_dir(home)).collect();
    if let Some(prefix) = exe.and_then(Path::parent).and_then(Path::parent) {
        dirs.push(prefix.join("share/nestlet/guest").join(VERSION));
    }
    dirs
}

/// What puts missing guest assets where a host looks for them.
const INSTALL_ASSETS: &str = if cfg!(target_os = "linux") {
    "run `nestlet daemon install --user`"
} else {
    "run the installer again"
};

fn pick_assets(dirs: &[PathBuf]) -> io::Result<GuestAssets> {
    for dir in dirs {
        if GUEST_FILES.iter().all(|name| dir.join(name).is_file()) {
            return Ok(GuestAssets {
                kernel: dir.join(KERNEL),
                initramfs: dir.join(INITRAMFS),
                boot_image: dir.join(BOOT_IMAGE),
                blank_disk: dir.join(BLANK_DISK),
                firmware: cfg!(target_os = "linux").then(|| dir.join(DIRECT_FIRMWARE)),
            });
        }
    }
    let searched: Vec<_> = dirs.iter().map(|dir| dir.display().to_string()).collect();
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "guest assets for nestlet {VERSION} are not installed (need {} in one directory); {INSTALL_ASSETS}. searched: {}",
            GUEST_FILES.join(", "),
            searched.join(", ")
        ),
    ))
}

/// The guest assets of this version, from the user data dir or next to the running binary.
pub(crate) fn guest_assets() -> io::Result<GuestAssets> {
    if let Some(engine) = engine() {
        return pick_assets(&[engine.join("guest")]);
    }
    if is_system() {
        return pick_assets(&[system_guest_dir()]).map_err(|error| {
            io::Error::new(
                error.kind(),
                error
                    .to_string()
                    .replace(INSTALL_ASSETS, "run `nestlet daemon install`"),
            )
        });
    }
    // The archive that holds this program holds its guest too.
    #[cfg(not(target_os = "linux"))]
    let dirs = guest_dirs(
        Err(io::ErrorKind::NotFound.into()),
        Some(&beside("nestletd")?),
    );
    #[cfg(target_os = "linux")]
    let dirs = guest_dirs(data_home(), env::current_exe().ok().as_deref());
    pick_assets(&dirs)
}

/// Known OVMF locations of the distributions: code and variable template of one build.
#[cfg(target_os = "linux")]
const FIRMWARE: [(&str, &str); 9] = [
    (
        "/usr/share/edk2/x64/OVMF_CODE.4m.fd",
        "/usr/share/edk2/x64/OVMF_VARS.4m.fd",
    ),
    (
        "/usr/share/edk2/x64/OVMF_CODE.fd",
        "/usr/share/edk2/x64/OVMF_VARS.fd",
    ),
    (
        "/usr/share/edk2/ovmf/OVMF_CODE.fd",
        "/usr/share/edk2/ovmf/OVMF_VARS.fd",
    ),
    (
        "/usr/share/OVMF/OVMF_CODE_4M.fd",
        "/usr/share/OVMF/OVMF_VARS_4M.fd",
    ),
    (
        "/usr/share/OVMF/OVMF_CODE.fd",
        "/usr/share/OVMF/OVMF_VARS.fd",
    ),
    (
        "/usr/share/edk2-ovmf/x64/OVMF_CODE.fd",
        "/usr/share/edk2-ovmf/x64/OVMF_VARS.fd",
    ),
    (
        "/usr/share/edk2-ovmf/OVMF_CODE.fd",
        "/usr/share/edk2-ovmf/OVMF_VARS.fd",
    ),
    (
        "/usr/share/qemu/OVMF_CODE.fd",
        "/usr/share/qemu/OVMF_VARS.fd",
    ),
    (
        "/usr/share/qemu/edk2-x86_64-code.fd",
        "/usr/share/qemu/edk2-i386-vars.fd",
    ),
];

#[cfg(any(target_os = "linux", test))]
fn pick_firmware(candidates: &[(&str, &str)]) -> io::Result<(PathBuf, PathBuf)> {
    candidates
        .iter()
        .find(|(code, vars)| Path::new(code).is_file() && Path::new(vars).is_file())
        .map(|(code, vars)| (code.into(), vars.into()))
        .ok_or_else(|| {
            let searched: Vec<_> = candidates.iter().map(|(code, _)| *code).collect();
            io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "OVMF firmware not found; install your distribution's OVMF/edk2 package or set `firmware` {{ code, vars_template }} in the host configuration. searched: {}",
                    searched.join(", ")
                ),
            )
        })
}

#[cfg(target_os = "linux")]
pub(crate) fn find_firmware() -> io::Result<(PathBuf, PathBuf)> {
    if let Some(engine) = engine() {
        let [code, vars] = ENGINE_FIRMWARE.map(|name| engine.join("firmware").join(name));
        return Ok((code, vars));
    }
    pick_firmware(&FIRMWARE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// An engine directory with every file, each empty, and the programs executable.
    #[cfg(unix)]
    fn engine_dir(root: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = root.join("engine");
        for (sub, names) in [
            ("bin", ENGINE_PROGRAMS.to_vec()),
            ("firmware", ENGINE_FIRMWARE.to_vec()),
            ("share/qemu", ENGINE_QEMU_DATA.to_vec()),
            ("guest", GUEST_FILES.to_vec()),
        ] {
            fs::create_dir_all(dir.join(sub)).unwrap();
            for name in names {
                let file = dir.join(sub).join(name);
                fs::write(&file, b"").unwrap();
                if sub == "bin" {
                    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
                }
            }
        }
        dir
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_is_complete_or_refused_naming_the_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = engine_dir(tmp.path());
        check_engine_dir(&dir).unwrap();
        for missing in [
            "bin/qemu-img",
            "bin/mkfs.ext4",
            "firmware/OVMF_VARS.fd",
            "guest/kernel",
        ] {
            let file = dir.join(missing);
            let kept = fs::read(&file).unwrap();
            fs::remove_file(&file).unwrap();
            let error = check_engine_dir(&dir).unwrap_err().to_string();
            assert!(error.contains(missing), "{error}");
            assert!(error.contains(&dir.display().to_string()), "{error}");
            fs::write(&file, kept).unwrap();
            if missing.starts_with("bin") {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        // A program that is not executable counts as missing.
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join("bin/passt"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            check_engine_dir(&dir)
                .unwrap_err()
                .to_string()
                .contains("bin/passt")
        );
        assert!(check_engine_dir(Path::new("relative")).is_err());
    }

    #[test]
    fn xdg_values_fall_back_to_home_and_must_be_absolute() {
        let os = |value: &str| Some(OsString::from(value));
        let path = |var, home| base(var, home, "X", ".local/state").unwrap();
        // A path without a drive is not absolute on Windows.
        let [x, h, state] = if cfg!(windows) {
            ["C:/x", "C:/h", "C:/h/.local/state"]
        } else {
            ["/x", "/h", "/h/.local/state"]
        };
        assert_eq!(path(os(x), os(h)), Path::new(x));
        assert_eq!(path(None, os(h)), Path::new(state));
        assert_eq!(path(os(""), os(h)), Path::new(state));
        assert_eq!(path(os("rel"), os(h)), Path::new(state));
        assert!(base(None, None, "X", "s").is_err());
    }

    #[test]
    fn assets_come_from_the_first_complete_directory_and_the_error_names_setup() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let shared = tmp.path().join("prefix/bin/nestletd");
        let dirs = guest_dirs(Ok(user.clone()), Some(&shared));
        assert_eq!(dirs[0], guest_dir(&user));
        assert_eq!(
            dirs[1],
            tmp.path().join("prefix/share/nestlet/guest").join(VERSION)
        );
        let error = pick_assets(&dirs).unwrap_err().to_string();
        assert!(error.contains(INSTALL_ASSETS), "{error}");
        assert!(error.contains(&dirs[0].display().to_string()), "{error}");
        assert!(error.contains(&dirs[1].display().to_string()), "{error}");

        // An incomplete directory is skipped; the complete one after it wins.
        fs::create_dir_all(&dirs[0]).unwrap();
        fs::write(dirs[0].join(KERNEL), b"").unwrap();
        fs::create_dir_all(&dirs[1]).unwrap();
        for name in GUEST_FILES {
            fs::write(dirs[1].join(name), b"").unwrap();
        }
        let found = pick_assets(&dirs).unwrap();
        assert_eq!(found.kernel, dirs[1].join(KERNEL));
        assert_eq!(found.blank_disk, dirs[1].join(BLANK_DISK));
        assert_eq!(
            found.firmware,
            cfg!(target_os = "linux").then(|| dirs[1].join(DIRECT_FIRMWARE))
        );
    }

    #[test]
    fn firmware_needs_both_files_and_the_error_lists_the_search() {
        let tmp = tempfile::tempdir().unwrap();
        let (code, vars) = (tmp.path().join("c.fd"), tmp.path().join("v.fd"));
        let (code_text, vars_text) = (code.to_str().unwrap(), vars.to_str().unwrap());
        fs::write(&code, b"").unwrap();
        let error = pick_firmware(&[(code_text, vars_text)]).unwrap_err();
        assert!(error.to_string().contains(code_text), "{error}");
        assert!(error.to_string().contains("firmware"), "{error}");
        fs::write(&vars, b"").unwrap();
        assert_eq!(
            pick_firmware(&[("/none", "/none"), (code_text, vars_text)]).unwrap(),
            (code, vars)
        );
    }
}
