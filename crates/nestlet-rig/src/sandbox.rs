//! Runs a command in a private user, PID and mount namespace with a copy-on-write view of the lab
//! store, so several real-host runs share a machine without seeing each other's QEMU processes or
//! state. The findings it encodes (why each mount is plain rather than part of the overlay) are in the comments of `init`.
//!
//! `run` (the `sandbox` command) makes the scratch directory and starts this binary again as
//! `sandbox-ns` inside new namespaces; that starts `sandbox-init`, PID 1, which mounts and runs the command.

use std::ffi::{CString, OsString};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};

const STORE_VAR: &str = "NESTLET_SYSTEM_DISK_STORE";
const CACHE_VAR: &str = "NESTLET_CACHE_DIR";

static CHILD: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward_kill(_: libc::c_int) {
    // async-signal-safe: kill PID 1 of the namespace, which takes everything inside with it
    unsafe { libc::kill(CHILD.load(Ordering::Relaxed), libc::SIGKILL) };
}

fn check(ret: libc::c_int) -> io::Result<()> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Runs `command` in the sandbox and returns its exit code (128 + signal when it was killed).
pub fn run(command: &[OsString]) -> io::Result<i32> {
    let store = PathBuf::from(std::env::var_os(STORE_VAR).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{STORE_VAR} is not set"),
        )
    })?);
    let scratch = std::env::temp_dir().join(format!(
        "sbx.{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos())
    ));
    // Overlay options are comma and colon separated and have no escape for a path.
    for path in [&store, &scratch] {
        if path.to_string_lossy().contains([',', ':']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} contains , or :", path.display()),
            ));
        }
    }
    std::fs::DirBuilder::new().mode(0o700).create(&scratch)?;
    let result = spawn(&store, &scratch, command);
    force_remove(&scratch);
    result
}

fn spawn(store: &Path, scratch: &Path, command: &[OsString]) -> io::Result<i32> {
    for dir in ["upper", "work", "lower", "images", "build", "ct"] {
        std::fs::create_dir(scratch.join(dir))?;
    }
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // The namespaces are made by the child, never by this process: this process must stay in the
    // host's mount namespace, or it would see the sandbox's mounts when it removes the scratch
    // directory and delete the store through them.
    let mut holder = Command::new(std::env::current_exe()?);
    holder
        .arg("sandbox-ns")
        .args(command)
        .env("SBX_STORE", store)
        .env("SBX_SCRATCH", scratch);
    unsafe {
        holder.pre_exec(move || {
            check(libc::unshare(
                libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID,
            ))?;
            // shortcut: std::fs after fork allocates; acceptable because this child is single-threaded
            std::fs::write("/proc/self/setgroups", "deny")?;
            std::fs::write("/proc/self/uid_map", format!("0 {uid} 1"))?;
            std::fs::write("/proc/self/gid_map", format!("0 {gid} 1"))?;
            // If this process is killed without a chance to clean up, the namespace dies with it.
            check(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL))
        });
    }
    let mut child = holder.spawn()?;
    CHILD.store(child.id() as i32, Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGTERM, forward_kill as *const () as usize);
        libc::signal(libc::SIGINT, forward_kill as *const () as usize);
    }
    let status = child.wait()?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}

fn mount(
    source: &str,
    target: &Path,
    fstype: Option<&str>,
    flags: libc::c_ulong,
    data: Option<&str>,
) -> io::Result<()> {
    let source = CString::new(source)?;
    let target_c = CString::new(target.as_os_str().as_encoded_bytes())?;
    let fstype = fstype.map(CString::new).transpose()?;
    let data = data.map(CString::new).transpose()?;
    check(unsafe {
        libc::mount(
            source.as_ptr(),
            target_c.as_ptr(),
            fstype.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            flags,
            data.as_ref()
                .map_or(std::ptr::null(), |s| s.as_ptr().cast()),
        )
    })
    .map_err(|e| io::Error::new(e.kind(), format!("mount {}: {e}", target.display())))
}

fn bind(from: &Path, onto: &Path) -> io::Result<()> {
    std::fs::create_dir_all(onto)?;
    mount(&from.to_string_lossy(), onto, None, libc::MS_BIND, None)
}

/// Runs in the new namespaces but is not PID 1 (the pid namespace applies to its children): starts
/// `sandbox-init` and returns its exit code.
pub fn hold(command: &[OsString]) -> io::Result<i32> {
    let mut init = Command::new(std::env::current_exe()?);
    init.arg("sandbox-init").args(command);
    unsafe {
        init.pre_exec(|| check(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL)));
    }
    let status = init.status()?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}

/// PID 1 of the namespace: mounts, runs the command, reaps what is left, returns its exit code.
pub fn init(command: &[OsString]) -> io::Result<i32> {
    let var = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other(format!("{name} is not set")))
    };
    let (store, scratch) = (var("SBX_STORE")?, var("SBX_SCRATCH")?);
    let (program, args) = command
        .split_first()
        .ok_or_else(|| io::Error::other("no command"))?;
    mount(
        "none",
        Path::new("/"),
        None,
        libc::MS_REC | libc::MS_PRIVATE,
        None,
    )?;
    mount(
        "proc",
        Path::new("/proc"),
        Some("proc"),
        libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
        None,
    )?;
    let lower = scratch.join("lower");
    bind(&store, &lower)?;
    let data = format!(
        "lowerdir={},upperdir={},workdir={}",
        lower.display(),
        scratch.join("upper").display(),
        scratch.join("work").display()
    );
    mount("overlay", &store, Some("overlay"), 0, Some(&data))?;
    // The host renames directories inside the image catalog, which an overlay refuses for ones
    // that exist in the lower layer (EXDEV): an empty catalog on its own mount.
    bind(&scratch.join("images"), &store.join("images"))?;
    // Its build directory too: creating directories inside a lower-layer directory fails (EIO).
    bind(&scratch.join("build"), &store.join("build"))?;
    // A new materialized disk is renamed from the temporary directory into the cache, and a cache
    // entry is a directory renamed into place: both need one plain mount, not the overlay. A copy
    // of the lab cache keeps the warm entries. The socket path under TMPDIR must stay short.
    let ct = store.join("ct");
    bind(&scratch.join("ct"), &ct)?;
    std::fs::create_dir(ct.join("tmp"))?;
    // Prepared disks are standalone. A short bind-mount path keeps QEMU's control sockets below
    // the Unix limit even when the content-addressed store is deep in the user's state directory.
    // Backed chains keep their original path: their qcow2 headers name their parent's absolute path.
    let mut disks = 0;
    let standalone = ["NESTLET_SYSTEM_DISK_ID", "NESTLET_BUILD_DISK_ID"]
        .iter()
        .all(|name| {
            let Some(id) = std::env::var_os(name).filter(|id| !id.is_empty()) else {
                return true;
            };
            disks += 1;
            let path = store
                .join("disks")
                .join(format!("{}.json", id.to_string_lossy()));
            std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|manifest| {
                    manifest
                        .get("parent")
                        .is_some_and(serde_json::Value::is_null)
                })
        });
    let runtime_store = if disks > 0 && standalone {
        let short = scratch.join("lab");
        std::fs::create_dir(&short)?;
        mount(
            &store.to_string_lossy(),
            &short,
            None,
            libc::MS_BIND | libc::MS_REC,
            None,
        )?;
        short
    } else {
        store.clone()
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .env("NESTLET_SYSTEM_DISK_STORE", &runtime_store)
        .env("NESTLET_IMAGE_DIR", runtime_store.join("images"))
        .env("TMPDIR", scratch.join("ct/tmp"));
    if let Some(cache) = std::env::var_os(CACHE_VAR) {
        let copy = scratch.join("ct/cache");
        // shortcut: shells out to cp -a to keep attributes and links; fine until the cache is large
        let status = Command::new("cp")
            .args(["-a", "--no-preserve=ownership"]) // only the caller is mapped in the namespace
            .arg(&cache)
            .arg(&copy)
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "copying the cache {cache:?} failed"
            )));
        }
        command.env(CACHE_VAR, copy);
    }
    let pid = command.spawn()?.id() as i32;
    loop {
        let mut status = 0;
        let reaped = unsafe { libc::waitpid(-1, &mut status, 0) };
        if reaped < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(io::Error::last_os_error());
        }
        if reaped == pid {
            return Ok(if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status)
            } else {
                128 + libc::WTERMSIG(status)
            });
        }
    }
}

/// Removes a directory tree, including overlayfs's work directory, which is created mode 000.
pub fn force_remove(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let child = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                force_remove(&child);
            } else {
                let _ = std::fs::remove_file(&child);
            }
        }
    }
    let _ = std::fs::remove_dir(path);
}
