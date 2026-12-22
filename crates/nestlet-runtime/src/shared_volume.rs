//! Host directories shared with a guest through `virtiofsd`, and physical copies of them.
//!
//! Everything that touches the owner's files runs as a worker (`nestletd --share-worker`
//! or `--copy-worker`) under the owner's own credentials: a child of the host in user mode, a
//! transient systemd service (`User=` owner, no `ProtectHome`, bound to the host's unit) in
//! system mode. There is no privileged fallback for an ordinary owner; root owners are the one
//! approved exception and `virtiofsd` still runs confined (namespace sandbox, reduced
//! capabilities, id mapping).

use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::OwnedFd,
        unix::{
            ffi::OsStringExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

use nestlet_vmm::spawn_owned;
use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat, openat, readlinkat, statat};

const READY_TIMEOUT: Duration = Duration::from_secs(30);
const SYSTEM_BASE: &str = "/run/nestlet/shares";
/// virtiofsd logs this once the sandbox is entered and it listens; the socket file alone exists earlier.
const READY_LINE: &[u8] = b"Waiting for vhost-user socket connection";

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

struct PendingChild(Option<nestlet_vmm::ManagedChild>);

impl Drop for PendingChild {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A running `virtiofsd` exporting one directory. Stopped and cleaned up on drop.
pub struct Share {
    socket: Option<PathBuf>,
    connected: Option<std::os::unix::net::UnixStream>,
    dir: Option<tempfile::TempDir>,
    run: Run,
}

enum Run {
    Process(nestlet_vmm::ManagedChild),
    #[cfg(target_os = "linux")]
    Owned(nestlet_vmm::ManagedChild),
    Unit(String),
}

#[cfg(target_os = "linux")]
pub(crate) struct OwnedShareSpec<'a> {
    pub owner: u32,
    pub source: &'a Path,
    pub read_only: bool,
    pub guest_uid: u32,
    pub guest_gid: u32,
    pub virtiofsd: &'a Path,
    pub timeout: Duration,
}

impl Share {
    /// Exports `source` (absolute) on a vhost-user socket, files seen by the guest as
    /// `guest_uid`/`guest_gid`. Returns only once the sandbox is entered and `virtiofsd` listens.
    pub fn start(
        owner: u32,
        source: &Path,
        read_only: bool,
        guest_uid: u32,
        guest_gid: u32,
        virtiofsd: &Path,
        system: bool,
    ) -> io::Result<Share> {
        if !source.is_absolute() || !virtiofsd.is_absolute() {
            return Err(invalid("share source and virtiofsd paths must be absolute"));
        }
        let dir = share_dir(owner, system)?;
        let socket = dir.path().join("s");
        let mut args: Vec<OsString> = vec![
            "--share-worker".into(),
            owner.to_string().into(),
            guest_uid.to_string().into(),
            guest_gid.to_string().into(),
            if read_only { "1" } else { "0" }.into(),
            // In system mode systemd owns the worker's lifetime (BindsTo the host unit).
            (if system { 0 } else { std::process::id() })
                .to_string()
                .into(),
            virtiofsd.into(),
            socket.clone().into(),
            source.into(),
        ];
        let run = if system {
            let unit = format!(
                "nestlet-share-{}-{}-{:x}.service",
                std::process::id(),
                UNITS.fetch_add(1, Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            let mut command = systemd_run(owner, Some(&unit))?;
            command
                .arg("--")
                .arg(std::env::current_exe()?)
                .args(args.drain(..));
            let out = match command.stdin(Stdio::null()).output() {
                Ok(out) => out,
                Err(error) => {
                    stop_unit(&unit);
                    return Err(error);
                }
            };
            if !out.status.success() {
                stop_unit(&unit);
                return Err(io::Error::other(format!(
                    "systemd-run failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            Run::Unit(unit)
        } else {
            require_self(owner)?;
            let mut command = Command::new(std::env::current_exe()?);
            command
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            Run::Process(spawn_owned(command)?)
        };
        let ready = socket.with_file_name("ready");
        let mut share = Share {
            socket: Some(socket),
            connected: None,
            dir: Some(dir),
            run,
        };
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            if fs::symlink_metadata(&ready).is_ok_and(|m| m.is_file()) {
                return Ok(share);
            }
            if !share.is_alive()? {
                return Err(io::Error::other(
                    "virtiofsd exited before it was ready (see the host log for its output)",
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "virtiofsd was not ready in time",
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Start the verified virtiofsd as an owned child on an anonymous socketpair.
    #[cfg(target_os = "linux")]
    pub(crate) fn start_owned(
        owner: &std::sync::Arc<nestlet_vmm::ProcessOwner>,
        spec: OwnedShareSpec<'_>,
    ) -> io::Result<Share> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::net::UnixStream;

        require_self(spec.owner)?;
        if !spec.source.is_absolute() || !spec.virtiofsd.is_absolute() {
            return Err(invalid("share source and virtiofsd paths must be absolute"));
        }
        let storage = owner
            .root::<crate::RuntimeStorage>()
            .ok_or_else(|| invalid("owned share needs runtime storage"))?;
        let (root, internal) = match storage.relative_path(spec.source) {
            Ok(relative) => (storage.open_dir(relative)?, true),
            Err(_) => {
                let slash = File::open("/")?;
                let name = std::ffi::CString::new(spec.source.as_os_str().as_bytes())
                    .map_err(|_| invalid("share path contains NUL"))?;
                #[repr(C)]
                struct OpenHow {
                    flags: u64,
                    mode: u64,
                    resolve: u64,
                }
                let how = OpenHow {
                    flags: (libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
                    mode: 0,
                    resolve: 0x10 | 0x02,
                };
                let fd = unsafe {
                    libc::syscall(
                        libc::SYS_openat2,
                        slash.as_raw_fd(),
                        name.as_ptr(),
                        &how,
                        std::mem::size_of::<OpenHow>(),
                    )
                };
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                (unsafe { File::from_raw_fd(fd as i32) }, false)
            }
        };
        let root = if Some(root.as_raw_fd()) == owner.mapped_target() {
            root.try_clone()?
        } else {
            root
        };
        let (client, server) = UnixStream::pair()?;
        let server = if Some(server.as_raw_fd()) == owner.mapped_target() {
            server.try_clone()?
        } else {
            server
        };
        let (mut logs, writer) = UnixStream::pair()?;
        logs.set_nonblocking(true)?;
        let mut command = Command::new(spec.virtiofsd);
        command
            .current_dir(format!("/proc/self/fd/{}", root.as_raw_fd()))
            .arg(format!("--connected-fd={}", server.as_raw_fd()))
            .args([
                "--shared-dir=.",
                if internal {
                    "--sandbox=chroot"
                } else {
                    "--sandbox=namespace"
                },
                "--inode-file-handles=never",
                "--modcaps=-dac_override:-dac_read_search:-fowner",
                "--cache=auto",
                "--log-level=info",
                "--translate-uid=squash-guest:0:0:4294967295",
                "--translate-gid=squash-guest:0:0:4294967295",
            ])
            .arg(format!("--translate-uid=host:0:{}:1", spec.guest_uid))
            .arg(format!("--translate-gid=host:0:{}:1", spec.guest_gid));
        if spec.read_only {
            command.arg("--readonly");
        }
        if internal {
            command.arg("--nestlet-confined-chroot");
        }
        let mut configured = nestlet_vmm::ProcessCommand::from_std(&command);
        configured.environment.clear();
        configured.isolate_share();
        if !internal {
            configured.set_verified_cwd(spec.source, root.try_clone()?.into());
        }
        configured.stderr = nestlet_vmm::ProcessRedirect::Fd(writer.into());
        configured.inherit.push(server.as_raw_fd());
        let mut child = nestlet_vmm::spawn_embedded(owner, configured)?;
        drop(server);
        drop(root);
        let started = Instant::now();
        let mut output = Vec::new();
        let result = (|| -> io::Result<()> {
            loop {
                let mut buffer = [0; 4096];
                match logs.read(&mut buffer) {
                    Ok(0) => {
                        return Err(io::Error::other("virtiofsd exited before becoming ready"));
                    }
                    Ok(count) => {
                        output.extend_from_slice(&buffer[..count]);
                        if output
                            .windows(READY_LINE.len())
                            .any(|window| window == READY_LINE)
                        {
                            logs.set_nonblocking(false)?;
                            thread::Builder::new()
                                .name("nestlet-share-log".into())
                                .spawn(move || {
                                    let _ = io::copy(&mut logs, &mut io::sink());
                                })?;
                            return Ok(());
                        }
                        if output.len() > 65536 {
                            return Err(io::Error::other(
                                "virtiofsd produced excessive startup diagnostics",
                            ));
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                }
                if let Some(status) = child.try_wait()? {
                    return Err(io::Error::other(format!(
                        "virtiofsd exited before readiness: {status}: {}",
                        String::from_utf8_lossy(&output)
                    )));
                }
                if started.elapsed() >= spec.timeout {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "virtiofsd readiness deadline exceeded",
                    ));
                }
                thread::sleep(
                    Duration::from_millis(10).min(spec.timeout.saturating_sub(started.elapsed())),
                );
            }
        })();
        if let Err(error) = result {
            let kill_error = child.kill().err();
            let cleanup = match child.try_wait() {
                Ok(Some(_)) => None,
                wait => {
                    let wait_error = wait.err();
                    let reaper = match child.defer_reap() {
                        Ok(()) => "cleanup remains unconfirmed; a temporary reaper is collecting the child".to_owned(),
                        Err(failure) => format!(
                            "child could not be collected and may remain a zombie: {failure}"
                        ),
                    };
                    Some(format!(
                        "{reaper}{}{}",
                        kill_error.map_or_else(String::new, |failure| format!(
                            "; kill failed: {failure}"
                        )),
                        wait_error.map_or_else(String::new, |failure| format!(
                            "; wait failed: {failure}"
                        )),
                    ))
                }
            };
            return Err(io::Error::new(
                error.kind(),
                match cleanup {
                    Some(cleanup) => format!("{error}; {cleanup}"),
                    None => error.to_string(),
                },
            ));
        }
        Ok(Share {
            socket: None,
            connected: Some(client),
            dir: None,
            run: Run::Owned(child),
        })
    }

    /// Transfer the single connected endpoint, or describe the daemon's named socket.
    pub fn take_endpoint(&mut self) -> io::Result<nestlet_vmm::FilesystemSocket> {
        if let Some(stream) = self.connected.take() {
            Ok(nestlet_vmm::FilesystemSocket::connected(stream))
        } else if let Some(path) = &self.socket {
            Ok(nestlet_vmm::FilesystemSocket::Path(path.clone()))
        } else {
            Err(io::Error::other("share endpoint has already been consumed"))
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn stop_owned(&mut self, timeout: Duration) -> io::Result<()> {
        let Run::Owned(child) = &mut self.run else {
            return Ok(());
        };
        drop(self.connected.take());
        let wait = |child: &mut nestlet_vmm::ManagedChild| {
            child.try_wait().map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("virtiofsd cleanup is unconfirmed: {error}"),
                )
            })
        };
        if wait(child)?.is_some() {
            return Ok(());
        }
        if let Err(error) = child.kill() {
            if wait(child)?.is_some() {
                return Ok(());
            }
            return Err(io::Error::new(
                error.kind(),
                format!("virtiofsd cleanup is unconfirmed; kill failed: {error}"),
            ));
        }
        let started = Instant::now();
        loop {
            if wait(child)?.is_some() {
                return Ok(());
            }
            if started.elapsed() >= timeout {
                return match child.defer_reap() {
                    Ok(()) => Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "virtiofsd cleanup is unconfirmed; a temporary reaper is collecting it",
                    )),
                    Err(error) => Err(io::Error::other(format!(
                        "virtiofsd could not be collected and may remain a zombie: {error}"
                    ))),
                };
            }
            thread::sleep(Duration::from_millis(10).min(timeout.saturating_sub(started.elapsed())));
        }
    }

    /// `false` once the worker (and so `virtiofsd`) is gone.
    pub fn is_alive(&mut self) -> io::Result<bool> {
        match &mut self.run {
            Run::Process(child) => Ok(child.try_wait()?.is_none()),
            #[cfg(target_os = "linux")]
            Run::Owned(child) => Ok(child.try_wait()?.is_none()),
            Run::Unit(unit) => {
                let out = Command::new("systemctl")
                    .args(["show", "--property=ActiveState", "--value", unit])
                    .stdin(Stdio::null())
                    .output()?;
                if !out.status.success() {
                    return Err(io::Error::other("systemctl show failed"));
                }
                Ok(matches!(out.stdout.trim_ascii(), b"active" | b"activating"))
            }
        }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        match &mut self.run {
            Run::Process(child) => {
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.terminate();
                    let deadline = Instant::now() + Duration::from_secs(3);
                    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(10));
                    }
                    if matches!(child.try_wait(), Ok(None)) {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            }
            #[cfg(target_os = "linux")]
            Run::Owned(child) => {
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                }
            }
            Run::Unit(unit) => stop_unit(unit),
        }
        drop(self.dir.take());
    }
}

fn stop_unit(unit: &str) {
    for verb in ["stop", "reset-failed"] {
        let _ = Command::new("systemctl")
            .args([verb, unit])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

static UNITS: AtomicU64 = AtomicU64::new(0);

/// Copies the contents of `source` into `destination` as `owner`, as plain files. The
/// destination must already exist, empty, owned by `owner` (mode 0700): the copy is written
/// by the owner's own worker, so nobody else races it. Symbolic links inside the source are
/// copied as links, never followed; the source is never modified and nothing is deleted on
/// failure (the caller owns `destination`). Hard links, xattrs, ownership, mode, timestamps and
/// FIFOs/sockets are reproduced; anything the owner's authority cannot reproduce (devices,
/// foreign owners, protected xattrs) fails the copy. Holes in sparse files are written as zeros.
pub fn copy_as_owner(
    owner: u32,
    source: &Path,
    destination: &Path,
    system: bool,
) -> io::Result<()> {
    if !source.is_absolute() || !destination.is_absolute() {
        return Err(invalid("copy paths must be absolute"));
    }
    let mut command = if system {
        let mut c = systemd_run(owner, None)?;
        c.args(["--wait", "--pipe", "--"])
            .arg(std::env::current_exe()?);
        c
    } else {
        require_self(owner)?;
        Command::new(std::env::current_exe()?)
    };
    command
        .arg("--copy-worker")
        .arg(owner.to_string())
        .arg(source)
        .arg(destination)
        .stdin(Stdio::null());
    let out = if system {
        command.output()?
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = PendingChild(Some(spawn_owned(command)?));
        let process = child.0.as_mut().expect("pending child is present");
        let mut stderr = Vec::new();
        process
            .take_stderr()
            .expect("stderr is piped")
            .read_to_end(&mut stderr)?;
        let status = process.wait()?;
        child.0.take();
        std::process::Output {
            status,
            stdout: Vec::new(),
            stderr,
        }
    };
    if !out.status.success() {
        let log = String::from_utf8_lossy(&out.stderr);
        let log: String = log.chars().take(4096).collect();
        return Err(io::Error::other(format!(
            "copy of {} failed: {}",
            source.display(),
            log.trim()
        )));
    }
    Ok(())
}

/// `systemd-run` for a service running as `owner`, bound to the host's own unit so a crash or
/// stop of the host takes it down. Runs in a fresh unit, so the host's `ProtectHome` does not apply.
fn systemd_run(owner: u32, unit: Option<&str>) -> io::Result<Command> {
    let host = host_unit()?;
    let gid = primary_gid(owner)?;
    let mut command = Command::new("systemd-run");
    command
        .args(["--quiet", "--collect", "--no-ask-password"])
        .arg(format!("--uid={owner}"))
        .arg(format!("--gid={gid}"))
        .arg(format!("--property=BindsTo={host}"))
        .arg(format!("--property=After={host}"))
        .args([
            "--property=ProtectHome=no",
            "--property=NoNewPrivileges=yes",
            "--property=KillMode=control-group",
            "--property=Restart=no",
            "--property=TimeoutStopSec=5s",
        ]);
    if let Some(unit) = unit {
        command.arg(format!("--unit={unit}"));
    }
    Ok(command)
}

/// The service unit this process runs in, from its cgroup.
fn host_unit() -> io::Result<String> {
    let cgroup = fs::read_to_string("/proc/self/cgroup")?;
    cgroup
        .lines()
        .filter_map(|line| line.rsplit('/').next())
        .find(|name| name.ends_with(".service"))
        .map(str::to_owned)
        .ok_or_else(|| invalid("a system host must run as a systemd service to run shares"))
}

fn primary_gid(uid: u32) -> io::Result<u32> {
    let mut buf = vec![0u8; 4096];
    loop {
        // SAFETY: zeroed passwd is a valid out-parameter; buf outlives the call.
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr().cast(), buf.len(), &mut found)
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        if found.is_null() {
            return Err(invalid(format!("uid {uid} has no account")));
        }
        return Ok(pw.pw_gid);
    }
}

/// Without systemd the host can only act as itself.
fn require_self(owner: u32) -> io::Result<()> {
    if rustix::process::geteuid().as_raw() != owner {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "a user host cannot run shares for another user",
        ));
    }
    Ok(())
}

/// A private directory only `owner` (and root) can enter, for the socket and ready marker.
fn share_dir(owner: u32, system: bool) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("share-");
    if !system {
        require_self(owner)?;
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        return builder.tempdir_in(base);
    }
    let base = Path::new(SYSTEM_BASE);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o711)
        .create(base)?;
    let meta = fs::symlink_metadata(base)?;
    if !meta.is_dir() || meta.uid() != 0 || meta.permissions().mode() & 0o022 != 0 {
        return Err(io::Error::other(format!(
            "{SYSTEM_BASE} is not a root-owned private directory"
        )));
    }
    let dir = builder.tempdir_in(base)?;
    std::os::unix::fs::chown(dir.path(), Some(owner), Some(primary_gid(owner)?))?;
    Ok(dir)
}

// ---- workers: run under the owner's identity -------------------------------------------------

static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: libc::c_int) {
    TERM.store(true, Ordering::Relaxed);
}

/// Entry for `nestletd --share-worker ...` and `--copy-worker ...`; returns the exit code.
pub fn worker(args: &[OsString]) -> i32 {
    let result = match args.first().and_then(|a| a.to_str()) {
        Some("--share-worker") => share_worker(&args[1..]),
        Some("--copy-worker") => copy_worker(&args[1..]).map(|()| 0),
        _ => Err(invalid("unknown worker")),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("nestletd: worker: {error}");
            1
        }
    }
}

fn number(arg: &OsStr) -> io::Result<u32> {
    arg.to_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("worker numbers must be decimal"))
}

/// The worker must really be `owner` (real, effective and saved ids), never a mix.
fn check_identity(owner: u32) -> io::Result<()> {
    let (mut r, mut e, mut sv) = (0, 0, 0);
    // SAFETY: three valid out-pointers.
    if unsafe { libc::getresuid(&mut r, &mut e, &mut sv) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if [r, e, sv].iter().any(|id| *id != owner) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "worker is not running as the volume owner",
        ));
    }
    Ok(())
}

/// Opens `source` as a directory without following a final symlink and makes it the cwd.
fn open_source(source: &Path) -> io::Result<OwnedFd> {
    let real = fs::canonicalize(source)?;
    let fd = openat(
        CWD,
        &real,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(fd)
}

fn share_worker(a: &[OsString]) -> io::Result<i32> {
    let [
        owner,
        guest_uid,
        guest_gid,
        ro,
        parent,
        virtiofsd,
        socket,
        source,
    ] = a
    else {
        return Err(invalid("share worker takes eight arguments"));
    };
    let (owner, guest_uid, guest_gid, parent) = (
        number(owner)?,
        number(guest_uid)?,
        number(guest_gid)?,
        number(parent)?,
    );
    check_identity(owner)?;
    let host_gid = rustix::process::getgid().as_raw();
    rustix::process::fchdir(open_source(Path::new(source))?)?;

    // SAFETY: the handler only stores to an atomic.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_term as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }

    let mut command = Command::new(virtiofsd);
    command
        .env_clear()
        .arg(format!("--socket-path={}", Path::new(socket).display()))
        .args([
            "--shared-dir=.",
            "--sandbox=namespace",
            "--inode-file-handles=never",
            "--modcaps=-dac_override:-dac_read_search:-fowner",
            "--cache=auto",
            "--log-level=info",
        ]);
    // Root uses a mount namespace without a user namespace; virtiofsd rejects uid/gid maps there.
    if owner != 0 {
        command
            .arg(format!("--uid-map=:0:{owner}:1:"))
            .arg(format!("--gid-map=:0:{host_gid}:1:"));
    }
    let mapped_gid = if owner == 0 { host_gid } else { 0 };
    command
        .arg("--translate-uid=squash-guest:0:0:4294967295")
        .arg(format!(
            "--translate-gid=squash-guest:0:{mapped_gid}:4294967295"
        ))
        .arg(format!("--translate-uid=host:0:{guest_uid}:1"))
        .arg(format!("--translate-gid=host:{mapped_gid}:{guest_gid}:1"));
    if ro == "1" {
        command.arg("--readonly");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let parent_pid = std::process::id() as libc::pid_t;
    // SAFETY: only prctl and getppid run between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent_pid {
                return Err(io::Error::other(
                    "the worker exited while starting virtiofsd",
                ));
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    let ready_seen = std::sync::Arc::new(AtomicBool::new(false));
    let flag = ready_seen.clone();
    let stderr = child.stderr.take().expect("stderr is piped");
    let log = thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let _ = io::stderr().write_all(&line);
            if line.windows(READY_LINE.len()).any(|w| w == READY_LINE) {
                flag.store(true, Ordering::SeqCst);
            }
            line.clear();
        }
    });

    let socket_path = Path::new(socket);
    let ready_path = socket_path.with_file_name("ready");
    let mut announced = false;
    let result = (|| -> io::Result<i32> {
        let code = loop {
            if TERM.load(Ordering::Relaxed)
                || (parent != 0
                    && rustix::process::getppid()
                        .is_none_or(|p| p.as_raw_nonzero().get() != parent as i32))
            {
                let _ = child.kill();
                let _ = child.wait();
                break 0;
            }
            if let Some(status) = child.try_wait()? {
                break status.code().filter(|c| *c != 0).unwrap_or(1);
            }
            if !announced
                && ready_seen.load(Ordering::SeqCst)
                && fs::symlink_metadata(socket_path)
                    .is_ok_and(|m| std::os::unix::fs::FileTypeExt::is_socket(&m.file_type()))
            {
                // Create-new with no following: the marker says "sandbox entered and listening".
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&ready_path)?;
                announced = true;
            }
            thread::sleep(Duration::from_millis(20));
        };
        Ok(code)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = log.join();
    result
}

fn copy_worker(a: &[OsString]) -> io::Result<()> {
    let [owner, source, destination] = a else {
        return Err(invalid("copy worker takes three arguments"));
    };
    copy_in_process(number(owner)?, Path::new(source), Path::new(destination))
}

pub(crate) fn copy_in_process(owner: u32, source: &Path, destination: &Path) -> io::Result<()> {
    check_identity(owner)?;
    copy_directories(owner, open_source(source)?, open_source(destination)?)
}

pub(crate) fn copy_in_storage(
    storage: &crate::RuntimeStorage,
    owner: u32,
    source: &Path,
    destination: &Path,
) -> io::Result<()> {
    check_identity(owner)?;
    let open = |path: &Path| match storage.relative_path(path) {
        Ok(relative) => storage.open_dir(relative).map(Into::into),
        Err(_) => open_source(path),
    };
    copy_directories(owner, open(source)?, open(destination)?)
}

fn copy_directories(owner: u32, root: OwnedFd, dest: OwnedFd) -> io::Result<()> {
    let meta = rustix::fs::fstat(&dest)?;
    if meta.st_uid != owner || meta.st_mode as u32 & 0o7777 != 0o700 {
        return Err(invalid(
            "copy destination must be a 0700 directory owned by the volume owner",
        ));
    }
    for entry in Dir::read_from(&dest)? {
        let entry = entry?;
        if entry.file_name() != c"." && entry.file_name() != c".." {
            return Err(invalid("copy destination must be empty"));
        }
    }
    let before = rustix::fs::fstat(&root)?;
    copy_dir(&root, &dest, &mut Links::new())?;
    let after = same(&root, &before, OsStr::new("the volume root"))?;
    // The root takes the source's exact mode too: 0700 is only how the empty destination starts.
    attributes(Node::Fd(&root), Node::Fd(&dest), &after)
}

type Links = HashMap<(u64, u64), (OwnedFd, OsString)>;

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

fn changed(name: &OsStr) -> io::Error {
    io::Error::other(format!(
        "{} changed while it was being copied",
        name.to_string_lossy()
    ))
}

/// The descriptor must still be the entry `statat` saw: a replaced entry fails the copy.
fn same(fd: &OwnedFd, st: &Stat, name: &OsStr) -> io::Result<Stat> {
    let now = rustix::fs::fstat(fd)?;
    if now.st_dev != st.st_dev
        || now.st_ino != st.st_ino
        || FileType::from_raw_mode(now.st_mode as _) != FileType::from_raw_mode(st.st_mode as _)
    {
        return Err(changed(name));
    }
    Ok(now)
}

/// Where an entry's extended attributes live: a descriptor, or (symlinks, special files, which
/// cannot be opened for it) the entry's name under its directory through `/proc/self/fd`.
enum Node<'a> {
    Fd(&'a OwnedFd),
    Entry(&'a OwnedFd, &'a OsStr),
}

impl Node<'_> {
    fn path(dir: &OwnedFd, name: &OsStr) -> PathBuf {
        PathBuf::from(format!(
            "/proc/self/fd/{}",
            std::os::fd::AsRawFd::as_raw_fd(dir)
        ))
        .join(name)
    }

    fn list(&self) -> io::Result<Vec<Vec<u8>>> {
        let mut size = 256;
        loop {
            let mut buf = vec![0u8; size];
            let got = match self {
                Node::Fd(fd) => rustix::fs::flistxattr(fd, &mut buf),
                Node::Entry(d, n) => rustix::fs::llistxattr(Self::path(d, n), &mut buf),
            };
            match got {
                Ok(n) => {
                    buf.truncate(n);
                    return Ok(buf
                        .split(|b| *b == 0)
                        .filter(|n| !n.is_empty())
                        .map(<[u8]>::to_vec)
                        .collect());
                }
                Err(rustix::io::Errno::RANGE) => size = size * 2 + 64,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn get(&self, name: &[u8]) -> io::Result<Vec<u8>> {
        let name = std::ffi::CString::new(name).map_err(|_| invalid("xattr name has NUL"))?;
        let mut size = 256;
        loop {
            let mut buf = vec![0u8; size];
            let got = match self {
                Node::Fd(fd) => rustix::fs::fgetxattr(fd, &name, &mut buf),
                Node::Entry(d, n) => rustix::fs::lgetxattr(Self::path(d, n), &name, &mut buf),
            };
            match got {
                Ok(n) => {
                    buf.truncate(n);
                    return Ok(buf);
                }
                Err(rustix::io::Errno::RANGE) => size *= 4,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn set(&self, name: &[u8], value: &[u8]) -> io::Result<()> {
        let name = std::ffi::CString::new(name).map_err(|_| invalid("xattr name has NUL"))?;
        let flags = rustix::fs::XattrFlags::empty();
        match self {
            Node::Fd(fd) => rustix::fs::fsetxattr(fd, &name, value, flags),
            Node::Entry(d, n) => rustix::fs::lsetxattr(Self::path(d, n), &name, value, flags),
        }
        .map_err(Into::into)
    }
}

/// Reproduces xattrs, ownership, mode and timestamps of `st` on `to`, or fails: whatever the
/// owner's authority cannot reproduce is an error, never a silently weaker copy. Order matters:
/// data, xattrs, ownership (clears set-id), mode, then times (nothing may touch the entry after).
/// Files and directories are changed through their open descriptor; a symlink or special file is
/// first pinned with an `O_PATH` descriptor (and must still be what was created), so a name
/// swapped for a symlink afterwards cannot redirect any of it to another file.
fn attributes(from: Node<'_>, to: Node<'_>, st: &Stat) -> io::Result<()> {
    for attr in from.list()? {
        to.set(&attr, &from.get(&attr)?)?;
    }
    let (uid, gid) = (
        Some(rustix::fs::Uid::from_raw(st.st_uid)),
        Some(rustix::fs::Gid::from_raw(st.st_gid)),
    );
    let mode = Mode::from_raw_mode((st.st_mode & 0o7777) as _);
    let at = rustix::fs::Timespec {
        tv_sec: st.st_atime as _,
        tv_nsec: st.st_atime_nsec as _,
    };
    let mt = rustix::fs::Timespec {
        tv_sec: st.st_mtime as _,
        tv_nsec: st.st_mtime_nsec as _,
    };
    let times = rustix::fs::Timestamps {
        last_access: at,
        last_modification: mt,
    };
    let kind = FileType::from_raw_mode(st.st_mode as _);
    match to {
        Node::Fd(fd) => {
            rustix::fs::fchown(fd, uid, gid)?;
            rustix::fs::fchmod(fd, mode)?;
            rustix::fs::futimens(fd, &times)?;
        }
        Node::Entry(dir, name) => {
            let pinned = openat(
                dir,
                name,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            let now = rustix::fs::fstat(&pinned)?;
            if FileType::from_raw_mode(now.st_mode as _) != kind
                || (kind != FileType::Symlink && now.st_rdev != st.st_rdev)
            {
                return Err(changed(name));
            }
            rustix::fs::chownat(&pinned, "", uid, gid, AtFlags::EMPTY_PATH)?;
            if kind != FileType::Symlink {
                // The magic link resolves to the pinned inode itself, whatever the name is now.
                let proc = format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&pinned));
                rustix::fs::chmodat(CWD, proc, mode, AtFlags::empty())?;
            }
            rustix::fs::utimensat(&pinned, "", &times, AtFlags::EMPTY_PATH)?;
        }
    }
    Ok(())
}

/// Copies the entries of `src` into the empty `dst` through descriptors, never following a
/// link, keeping hard links, xattrs, ownership, mode and timestamps; any entry or attribute it
/// cannot reproduce is an error.
fn copy_dir(src: &OwnedFd, dst: &OwnedFd, links: &mut Links) -> io::Result<()> {
    let mut names = Vec::new();
    for entry in Dir::read_from(src)? {
        let name = entry?.file_name().to_bytes().to_vec();
        if name != b"." && name != b".." {
            names.push(OsString::from_vec(name));
        }
    }
    for name in names {
        let st = statat(src, &name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = FileType::from_raw_mode(st.st_mode as _);
        let key = (st.st_dev as u64, st.st_ino as u64);
        let linked = kind != FileType::Directory && st.st_nlink > 1;
        if linked && let Some((dir, first)) = links.get(&key) {
            rustix::fs::linkat(dir, first, dst, &name, AtFlags::empty())?;
            continue;
        }
        match kind {
            FileType::Directory => {
                rustix::fs::mkdirat(dst, &name, Mode::RWXU)?;
                let from = openat(src, &name, DIR_FLAGS, Mode::empty())?;
                let to = openat(dst, &name, DIR_FLAGS, Mode::empty())?;
                same(&from, &st, &name)?;
                copy_dir(&from, &to, links)?;
                let now = same(&from, &st, &name)?;
                attributes(Node::Fd(&from), Node::Fd(&to), &now)?;
            }
            FileType::RegularFile => {
                let from = openat(
                    src,
                    &name,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )?;
                same(&from, &st, &name)?;
                let to = openat(
                    dst,
                    &name,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::RUSR | Mode::WUSR,
                )?;
                let from = File::from(from);
                let mut to = File::from(to);
                let copied = io::copy(&mut &from, &mut to)?;
                let (from, to) = (OwnedFd::from(from), OwnedFd::from(to));
                let now = same(&from, &st, &name)?;
                if copied != now.st_size as u64
                    || (now.st_mtime, now.st_mtime_nsec) != (st.st_mtime, st.st_mtime_nsec)
                {
                    return Err(changed(&name));
                }
                attributes(Node::Fd(&from), Node::Fd(&to), &st)?;
            }
            FileType::Symlink => {
                let target = readlinkat(src, &name, Vec::new())?;
                rustix::fs::symlinkat(target.as_c_str(), dst, &name)?;
                attributes(Node::Entry(src, &name), Node::Entry(dst, &name), &st)?;
            }
            FileType::Fifo
            | FileType::Socket
            | FileType::CharacterDevice
            | FileType::BlockDevice => {
                // Devices need CAP_MKNOD: for an ordinary owner this fails the copy, as it must.
                let mode = Mode::from_raw_mode((st.st_mode as u32 & 0o777) as _);
                rustix::fs::mknodat(dst, &name, kind, mode, st.st_rdev as _)?;
                attributes(Node::Entry(src, &name), Node::Entry(dst, &name), &st)?;
            }
            FileType::Unknown => {
                return Err(io::Error::other(format!(
                    "{} has a file type that cannot be copied",
                    name.to_string_lossy()
                )));
            }
        }
        if linked {
            links.insert(key, (dst.try_clone()?, name));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/shared_volume.rs"]
mod tests;
