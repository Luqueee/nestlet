//! `nestlet-host --managed --socket <path>`: a per-application supervisor.
//!
//! The supervisor is the leader of a session and process group of its own and runs the ordinary host server
//! (`nestlet-host CONFIG.json`) as a child inside it, so QEMU and every other child the server
//! starts stay in the group. Application protocol:
//!
//! * fd 3 is the application's lifetime pipe: the supervisor only reads it and treats EOF as the
//!   application being gone.
//! * fd 4 receives at most one JSON line (at most [`REPLY_MAX`] bytes): `ready` once the socket
//!   accepts connections, or `error` with a code, a message and `cleanup` (`none`, `confirmed` or
//!   `uncertain`).
//!
//! Teardown signals members of the group one by one through pidfds after checking the group
//! again, never `kill(-pgid)` (the supervisor itself is a member and a recorded PID is never a
//! target). Cleanup is `confirmed` only when no live member is left in the group. With the lock
//! file below a later host can tell whether anything may still be alive; if the supervisor is
//! killed outright, nothing here claims the guests were cleaned up.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{fs::OpenOptionsExt, net::UnixStream, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use libc::{c_int, pid_t};

pub const REPLY_MAX: usize = 4096;
/// Exit status when the group could not be confirmed gone.
pub const UNCERTAIN: i32 = 70;
const STDERR_TAIL: usize = 1024;
const PROFILE_MAX: u64 = 64 * 1024;

#[derive(Clone, Copy)]
pub struct Timeouts {
    pub ready: Duration,
    pub grace: Duration,
    pub kill: Duration,
}

pub const TIMEOUTS: Timeouts = Timeouts {
    ready: Duration::from_secs(30),
    grace: Duration::from_secs(10),
    kill: Duration::from_secs(5),
};

#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

fn fail(code: &'static str, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
    }
}

/// The reply line, capped at [`REPLY_MAX`] bytes including the newline.
pub fn error_line(code: &str, message: &str, cleanup: &str) -> String {
    let mut message: String = message.to_owned();
    loop {
        let line = format!(
            "{{\"status\":\"error\",\"code\":{},\"message\":{},\"cleanup\":{}}}\n",
            json_str(code),
            json_str(&message),
            json_str(cleanup)
        );
        if line.len() <= REPLY_MAX {
            return line;
        }
        let cut = message
            .len()
            .saturating_sub(line.len() - REPLY_MAX + 8)
            .min(message.len());
        let mut cut = cut.min(message.len().saturating_sub(1));
        while !message.is_char_boundary(cut) {
            cut -= 1;
        }
        message.truncate(cut);
    }
}

pub fn ready_line(socket: &Path) -> String {
    format!(
        "{{\"status\":\"ready\",\"socket\":{}}}\n",
        json_str(&socket.to_string_lossy())
    )
}

fn json_str(text: &str) -> String {
    serde_json::to_string(text).expect("a string always serializes")
}

/// `nestlet-host --managed` takes exactly `--socket <absolute path>`.
pub fn parse(args: &[OsString]) -> Result<PathBuf, Failure> {
    match args {
        [flag, path] if flag == "--socket" => {
            let path = PathBuf::from(path);
            if path.is_absolute() && path.file_name().is_some() {
                Ok(path)
            } else {
                Err(fail("usage", "--socket must be an absolute socket path"))
            }
        }
        _ => Err(fail(
            "usage",
            "usage: nestlet-host --managed --socket <absolute-path>",
        )),
    }
}

pub fn profile_path(
    nestlet_config: Option<OsString>,
    xdg: Option<OsString>,
    home: Option<OsString>,
) -> Result<PathBuf, Failure> {
    let non_empty = |v: Option<OsString>| v.filter(|v| !v.is_empty());
    if let Some(path) = non_empty(nestlet_config) {
        return Ok(path.into());
    }
    let base = match (non_empty(xdg), non_empty(home)) {
        (Some(xdg), _) => PathBuf::from(xdg),
        (None, Some(home)) => PathBuf::from(home).join(".config"),
        _ => {
            return Err(fail(
                "config_missing",
                "set NESTLET_CONFIG or HOME to locate the host profile",
            ));
        }
    };
    Ok(base.join("nestlet/host.json"))
}

/// The host configuration for `socket`: the profile with the socket added. The server validates
/// the rest when it loads the file.
pub fn host_config(profile: &Path, socket: &Path) -> Result<String, Failure> {
    let file = File::open(profile).map_err(|e| {
        fail(
            "config_missing",
            format!("cannot open host profile {}: {e}", profile.display()),
        )
    })?;
    let mut bytes = Vec::new();
    file.take(PROFILE_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| fail("config_invalid", format!("cannot read host profile: {e}")))?;
    if bytes.len() as u64 > PROFILE_MAX {
        return Err(fail("config_invalid", "host profile exceeds 64 KiB"));
    }
    let mut value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| fail("config_invalid", format!("invalid host profile JSON: {e}")))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| fail("config_invalid", "host profile must be a JSON object"))?;
    if object.contains_key("socket") {
        return Err(fail(
            "config_invalid",
            "host profile must not set socket; the application chooses it",
        ));
    }
    let socket = socket
        .to_str()
        .ok_or_else(|| fail("usage", "socket path must be UTF-8"))?;
    object.insert("socket".into(), socket.into());
    Ok(value.to_string())
}

// ---- process-group helpers -------------------------------------------------------------

/// `(state, pgrp)` of a process from `/proc/<pid>/stat`.
fn stat(pid: pid_t) -> io::Result<Option<(char, pid_t)>> {
    stat_in(Path::new("/proc"), pid)
}

/// `Ok(None)` only when the process is gone; any other failure or unparsable file is an error,
/// because it means the process cannot be shown to be outside the group.
fn stat_in(root: &Path, pid: pid_t) -> io::Result<Option<(char, pid_t)>> {
    let text = match fs::read_to_string(root.join(pid.to_string()).join("stat")) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let bad = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unparsable stat of {pid}"),
        )
    };
    let rest = &text[text.rfind(')').ok_or_else(bad)? + 1..];
    let mut fields = rest.split_whitespace();
    let state = fields
        .next()
        .and_then(|f| f.chars().next())
        .ok_or_else(bad)?;
    fields.next().ok_or_else(bad)?; // ppid
    let pgrp = fields.next().and_then(|f| f.parse().ok()).ok_or_else(bad)?;
    Ok(Some((state, pgrp)))
}

/// Live (non-zombie) members of `pgid` other than this process. An error means the group could
/// not be enumerated, never "empty".
fn members(pgid: pid_t) -> io::Result<Vec<pid_t>> {
    members_in(Path::new("/proc"), pgid, std::process::id() as pid_t)
}

fn members_in(root: &Path, pgid: pid_t, me: pid_t) -> io::Result<Vec<pid_t>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<pid_t>().ok()) else {
            continue;
        };
        if pid != me && matches!(stat_in(root, pid)?, Some((s, g)) if g == pgid && s != 'Z') {
            found.push(pid);
        }
    }
    Ok(found)
}

/// Signal `pid` only if it is still the process we looked at and still in `pgid`.
fn signal_member(pid: pid_t, pgid: pid_t, signal: c_int) {
    // SAFETY: plain syscalls with valid arguments; the pidfd is closed below.
    unsafe {
        let fd = libc::syscall(libc::SYS_pidfd_open, pid, 0) as c_int;
        if fd < 0 {
            return;
        }
        if matches!(stat(pid), Ok(Some((s, g))) if g == pgid && s != 'Z') {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd,
                signal,
                std::ptr::null::<()>(),
                0,
            );
        }
        libc::close(fd);
    }
}

fn set_cloexec(fd: RawFd, on: bool) {
    // SAFETY: fcntl on an fd we own.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        libc::fcntl(
            fd,
            libc::F_SETFD,
            if on {
                flags | libc::FD_CLOEXEC
            } else {
                flags & !libc::FD_CLOEXEC
            },
        );
    }
}

fn fd_is_open(fd: RawFd) -> bool {
    // SAFETY: F_GETFD only inspects the descriptor.
    unsafe { libc::fcntl(fd, libc::F_GETFD) >= 0 }
}

// ---- the supervisor --------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The lifetime pipe ended or the supervisor was asked to stop.
    OwnerGone,
    ServerExited(String),
    NotReady(Failure),
}

struct Supervisor {
    pgid: pid_t,
    server: pid_t,
    /// Reap every child (we are the subreaper) rather than only the server.
    reap_all: bool,
    server_status: Option<c_int>,
    timeouts: Timeouts,
}

impl Supervisor {
    fn reap(&mut self) {
        loop {
            let mut status = 0;
            // SAFETY: waitpid with a valid out pointer.
            let pid = unsafe {
                libc::waitpid(
                    if self.reap_all { -1 } else { self.server },
                    &mut status,
                    libc::WNOHANG,
                )
            };
            if pid <= 0 {
                return;
            }
            if pid == self.server {
                self.server_status = Some(status);
            }
        }
    }

    fn signal_all(&self, signal: c_int) {
        // Best effort: if the group cannot be listed, `wait_empty` will not confirm it either.
        for pid in members(self.pgid).unwrap_or_default() {
            signal_member(pid, self.pgid, signal);
        }
    }

    fn wait_empty(&mut self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            self.reap();
            if members(self.pgid).is_ok_and(|m| m.is_empty()) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Ask the group to stop, then force it. True only if no live member remains.
    fn teardown(&mut self) -> bool {
        self.signal_all(libc::SIGTERM);
        if self.wait_empty(self.timeouts.grace) {
            return true;
        }
        let deadline = Instant::now() + self.timeouts.kill;
        loop {
            self.signal_all(libc::SIGKILL);
            if self.wait_empty(Duration::from_millis(200)) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
        }
    }
}

fn describe(status: c_int) -> String {
    if libc::WIFEXITED(status) {
        format!("exited with status {}", libc::WEXITSTATUS(status))
    } else if libc::WIFSIGNALED(status) {
        format!("killed by signal {}", libc::WTERMSIG(status))
    } else {
        format!("ended with wait status {status}")
    }
}

pub struct Spec {
    pub child: Command,
    pub socket: PathBuf,
    pub life: File,
    /// Signal descriptor whose readability means "stop"; none in tests.
    pub stop: Option<RawFd>,
    /// This process leads the group (production). Otherwise the child gets a group of its own.
    pub leader: bool,
    pub timeouts: Timeouts,
}

/// Start the server, report on `reply`, watch both ends, then tear the group down.
/// Returns the outcome and whether cleanup is confirmed.
pub fn supervise(spec: Spec, reply: &mut impl Write) -> (Outcome, bool) {
    let Spec {
        mut child,
        socket,
        life,
        stop,
        leader,
        timeouts,
    } = spec;
    if !leader {
        child.process_group(0);
    }
    let mut spawned = match child.stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                Outcome::NotReady(fail(
                    "start_failed",
                    format!("cannot start host server: {e}"),
                )),
                true,
            );
        }
    };
    let server = spawned.id() as pid_t;
    // Forward the server's stderr and keep its tail for error messages.
    let stderr_tail = Arc::new(Mutex::new(Vec::new()));
    let forwarder = spawned.stderr.take().map(|mut pipe| {
        let tail = stderr_tail.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let _ = io::stderr().write_all(&buf[..n]);
                let mut t = tail.lock().unwrap();
                t.extend_from_slice(&buf[..n]);
                let excess = t.len().saturating_sub(STDERR_TAIL);
                t.drain(..excess);
            }
        })
    });
    let pgid = if leader {
        std::process::id() as pid_t
    } else {
        server
    };
    let mut sup = Supervisor {
        pgid,
        server,
        reap_all: leader,
        server_status: None,
        timeouts,
    };
    // SAFETY: pidfd_open on our own child; closed before returning.
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, server, 0) } as c_int;

    let started = Instant::now();
    let mut ready = false;
    let outcome = loop {
        let mut fds = vec![
            libc::pollfd {
                fd: life.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: pidfd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if let Some(fd) = stop {
            fds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let wait = if ready { 200 } else { 50 };
        // SAFETY: fds is a valid slice of pollfd.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, wait) };
        sup.reap();
        if fds[0].revents != 0 {
            let mut buf = [0u8; 64];
            // Anything the application writes is ignored; only the end of the pipe matters.
            if matches!((&life).read(&mut buf), Ok(0) | Err(_)) {
                break Outcome::OwnerGone;
            }
        }
        if fds.get(2).is_some_and(|f| f.revents != 0) {
            break Outcome::OwnerGone;
        }
        if sup.server_status.is_some() || fds[1].revents != 0 {
            sup.reap();
            // A server that wrote and died at once may not have had its stderr read yet; a
            // descendant that keeps the pipe open only costs this bounded wait.
            let drained = Instant::now() + Duration::from_millis(250);
            while forwarder.as_ref().is_some_and(|f| !f.is_finished()) && Instant::now() < drained {
                std::thread::sleep(Duration::from_millis(5));
            }
            let tail = String::from_utf8_lossy(&stderr_tail.lock().unwrap())
                .trim()
                .to_owned();
            let status = sup.server_status.map_or("ended".to_owned(), describe);
            break Outcome::ServerExited(if tail.is_empty() {
                status
            } else {
                format!("{status}: {tail}")
            });
        }
        if !ready {
            if UnixStream::connect(&socket).is_ok() {
                ready = true;
                let _ = reply.write_all(ready_line(&socket).as_bytes());
            } else if started.elapsed() >= timeouts.ready {
                break Outcome::NotReady(fail(
                    "ready_timeout",
                    "host server did not start listening in time",
                ));
            }
        }
    };
    if pidfd >= 0 {
        // SAFETY: we opened it above.
        unsafe { libc::close(pidfd) };
    }
    let confirmed = sup.teardown();
    (outcome, confirmed)
}

// ---- entry point -----------------------------------------------------------------------

fn take_fd(fd: RawFd) -> Option<File> {
    // SAFETY: the application contract hands us descriptors 3 and 4; they are checked open.
    fd_is_open(fd).then(|| unsafe { File::from_raw_fd(fd) })
}

fn say(reply: &mut File, line: String) {
    let _ = reply.write_all(line.as_bytes());
}

pub fn run(args: &[OsString]) -> i32 {
    let (Some(life), Some(mut reply)) = (take_fd(3), take_fd(4)) else {
        eprintln!(
            "nestlet-host --managed: descriptors 3 (lifetime pipe) and 4 (reply) must be open"
        );
        return 2;
    };
    set_cloexec(3, true);
    set_cloexec(4, true);
    let bail = |reply: &mut File, f: Failure, cleanup: &str| {
        eprintln!("nestlet-host --managed: {}: {}", f.code, f.message);
        say(reply, error_line(f.code, &f.message, cleanup));
        1
    };

    let socket = match parse(args) {
        Ok(s) => s,
        Err(f) => return bail(&mut reply, f, "none"),
    };
    let var = |k| std::env::var_os(k);
    let config = match profile_path(var("NESTLET_CONFIG"), var("XDG_CONFIG_HOME"), var("HOME"))
        .and_then(|p| host_config(&p, &socket))
    {
        Ok(c) => c,
        Err(f) => return bail(&mut reply, f, "none"),
    };

    // Lead a session and process group of our own (the host records both and a later host sweeps
    // only when no process remains in either), and adopt orphaned descendants so they can be
    // reaped. If we cannot be both leaders, nothing starts.
    // SAFETY: plain process-control syscalls.
    unsafe {
        let me = libc::getpid();
        if libc::getsid(0) != me && libc::setsid() < 0 {
            let e = io::Error::last_os_error();
            return bail(
                &mut reply,
                fail("group_failed", format!("cannot lead a session: {e}")),
                "none",
            );
        }
        if libc::getsid(0) != me || libc::getpgrp() != me {
            return bail(
                &mut reply,
                fail(
                    "group_failed",
                    "not the leader of a private session and group",
                ),
                "none",
            );
        }
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0);
    }

    let dir = match socket
        .parent()
        .ok_or_else(|| io::Error::other("socket has no directory"))
        .and_then(|parent| {
            tempfile::Builder::new()
                .prefix("nestlet-session.")
                .tempdir_in(parent)
        }) {
        Ok(d) => d.keep(),
        Err(e) => {
            return bail(
                &mut reply,
                fail(
                    "session_failed",
                    format!("cannot create session directory: {e}"),
                ),
                "none",
            );
        }
    };
    // Held by the supervisor and, by inheritance, by every group member: while it is locked a
    // later host must not sweep this session. It is not a guarantee against a process that closes it.
    let lock = match OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join("lock"))
    {
        // SAFETY: flock on an fd we own.
        Ok(f) if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 => f,
        _ => {
            return bail(
                &mut reply,
                fail("session_failed", "cannot lock the session directory"),
                "none",
            );
        }
    };
    set_cloexec(lock.as_raw_fd(), false);
    let config_file = dir.join("config.json");
    if let Err(e) = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&config_file)
        .and_then(|mut f| f.write_all(config.as_bytes()))
    {
        return bail(
            &mut reply,
            fail(
                "session_failed",
                format!("cannot write host configuration: {e}"),
            ),
            "none",
        );
    }

    // SIGTERM/SIGINT/SIGHUP become a "stop" request through a signalfd; the server gets them back.
    // SAFETY: standard sigset/signalfd calls on local values.
    let stop = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        libc::signalfd(-1, &set, libc::SFD_CLOEXEC)
    };

    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            return bail(
                &mut reply,
                fail("start_failed", format!("cannot find host executable: {e}")),
                "none",
            );
        }
    };
    let mut child = Command::new(exe);
    child.arg(&config_file).env("NESTLET_RUNTIME_SESSION", &dir);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        child.pre_exec(|| {
            let mut empty: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut empty);
            libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
            Ok(())
        });
    }
    let (outcome, confirmed) = supervise(
        Spec {
            child,
            socket,
            life,
            stop: (stop >= 0).then_some(stop),
            leader: true,
            timeouts: TIMEOUTS,
        },
        &mut reply,
    );

    // The group is gone: release our lock, then let the store reclaim the server's scratch data.
    // Without a confirmed-empty group nothing is reclaimed, whatever happens to the lock.
    drop(lock);
    let mut reclaim_failure = None;
    if confirmed {
        let store = serde_json::from_str::<serde_json::Value>(&config)
            .ok()
            .and_then(|c| c.pointer("/system/store")?.as_str().map(PathBuf::from));
        if let Some(store) = store {
            match nestlet_runtime::SystemDiskStore::reclaim_host_scratch(&store, &dir) {
                Ok(true) => {}
                Ok(false) => reclaim_failure = Some("the session lock is still held".to_owned()),
                Err(e) => reclaim_failure = Some(format!("cannot reclaim host scratch: {e}")),
            }
        }
    }
    let confirmed = confirmed && reclaim_failure.is_none();
    let cleanup = if confirmed { "confirmed" } else { "uncertain" };
    let (code, mut message, exit) = match outcome {
        Outcome::OwnerGone => (
            "owner_gone",
            "the application ended or the supervisor was stopped".to_owned(),
            0,
        ),
        Outcome::ServerExited(m) => ("server_exited", format!("host server {m}"), 1),
        Outcome::NotReady(f) => (f.code, f.message, 1),
    };
    if let Some(failure) = reclaim_failure {
        message = format!("{message}; {failure}");
    }
    if confirmed {
        let _ = fs::remove_file(&config_file);
        let _ = fs::remove_file(dir.join("lock"));
        // Whatever the server left for a later sweep keeps the directory alive.
        let _ = fs::remove_dir(&dir);
    } else {
        let _ = fs::write(dir.join("unclean"), format!("{code}: {message}\n"));
    }
    eprintln!("nestlet-host --managed: {code}: {message} (cleanup {cleanup})");
    // Before READY the application is waiting for an answer; afterwards it is already gone.
    if exit != 0 || !confirmed {
        say(&mut reply, error_line(code, &message, cleanup));
    }
    if confirmed { exit } else { UNCERTAIN }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn pipe() -> (File, File) {
        let mut fds = [0; 2];
        // SAFETY: pipe2 fills two fresh descriptors that we take ownership of.
        unsafe {
            assert_eq!(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC), 0);
            (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1]))
        }
    }

    fn spec(script: &str, socket: &Path, life: File, ready: Duration) -> Spec {
        let mut child = Command::new("sh");
        child.args(["-c", script]);
        let timeouts = Timeouts {
            ready,
            grace: Duration::from_secs(5),
            kill: Duration::from_secs(5),
        };
        Spec {
            child,
            socket: socket.into(),
            life,
            stop: None,
            leader: false,
            timeouts,
        }
    }

    fn gone(pid: pid_t) -> bool {
        matches!(stat(pid), Ok(None) | Ok(Some(('Z', _))))
    }

    #[test]
    fn replies_are_bounded_single_json_lines() {
        let line = error_line("server_exited", &"é".repeat(10_000), "uncertain");
        assert!(line.len() <= REPLY_MAX && line.ends_with('\n'));
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            (v["status"].as_str(), v["cleanup"].as_str()),
            (Some("error"), Some("uncertain"))
        );
        assert!(ready_line(Path::new("/a/b.sock")).contains("\"ready\""));
    }

    #[test]
    fn arguments_and_profile_location() {
        let os = |s: &str| OsString::from(s);
        assert_eq!(
            parse(&[os("--socket"), os("/a/s")]),
            Ok(PathBuf::from("/a/s"))
        );
        for bad in [
            vec![],
            vec![os("--socket")],
            vec![os("--socket"), os("rel")],
            vec![os("--socket"), os("/a/s"), os("x")],
        ] {
            assert_eq!(parse(&bad).unwrap_err().code, "usage");
        }
        let p = |c, x, h| profile_path(c, x, h).map_err(|f| f.code);
        assert_eq!(
            p(Some(os("/c.json")), Some(os("/x")), None),
            Ok("/c.json".into())
        );
        assert_eq!(
            p(None, Some(os("/x")), Some(os("/h"))),
            Ok("/x/nestlet/host.json".into())
        );
        assert_eq!(
            p(None, Some(os("")), Some(os("/h"))),
            Ok("/h/.config/nestlet/host.json".into())
        );
        assert_eq!(p(None, None, None), Err("config_missing"));
    }

    #[test]
    fn profile_gets_the_socket_and_may_not_choose_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.json");
        assert_eq!(
            host_config(&path, Path::new("/s")).unwrap_err().code,
            "config_missing"
        );
        fs::write(&path, r#"{"lease_ms": 5}"#).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&host_config(&path, Path::new("/s")).unwrap()).unwrap();
        assert_eq!(
            (v["socket"].as_str(), v["lease_ms"].as_u64()),
            (Some("/s"), Some(5))
        );
        for bad in [r#"{"socket":"/x"}"#, "[]", "nope"] {
            fs::write(&path, bad).unwrap();
            assert_eq!(
                host_config(&path, Path::new("/s")).unwrap_err().code,
                "config_invalid"
            );
        }
    }

    #[test]
    fn unreadable_proc_never_counts_as_an_empty_group() {
        let dir = tempfile::tempdir().unwrap();
        // The root cannot be listed.
        assert!(members_in(&dir.path().join("missing"), 1, 0).is_err());
        // A process whose stat cannot be read (here: a directory) or parsed is an error...
        fs::create_dir_all(dir.path().join("7/stat")).unwrap();
        assert!(members_in(dir.path(), 1, 0).is_err());
        fs::remove_dir_all(dir.path().join("7")).unwrap();
        fs::create_dir(dir.path().join("7")).unwrap();
        fs::write(dir.path().join("7/stat"), "garbage").unwrap();
        assert!(members_in(dir.path(), 1, 0).is_err());
        // ...while a process that vanished is just gone, and a readable member is reported.
        fs::remove_file(dir.path().join("7/stat")).unwrap();
        assert_eq!(members_in(dir.path(), 1, 0).unwrap(), Vec::<pid_t>::new());
        fs::write(dir.path().join("7/stat"), "7 (a b) S 1 5 5 0").unwrap();
        assert_eq!(members_in(dir.path(), 5, 0).unwrap(), vec![7]);
        assert!(members_in(dir.path(), 5, 7).unwrap().is_empty());
    }

    #[test]
    fn server_dying_before_ready_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (life, _keep) = pipe();
        let mut reply = Vec::new();
        let s = spec(
            "echo boom >&2; exit 3",
            &dir.path().join("s"),
            life,
            Duration::from_secs(10),
        );
        let (outcome, confirmed) = supervise(s, &mut reply);
        assert!(confirmed && reply.is_empty());
        match outcome {
            Outcome::ServerExited(m) => {
                assert!(m.contains("status 3") && m.contains("boom"), "{m}")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn server_that_never_listens_times_out_and_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let (life, _keep) = pipe();
        let (outcome, confirmed) = supervise(
            spec(
                "sleep 60 & wait",
                &dir.path().join("s"),
                life,
                Duration::from_millis(300),
            ),
            &mut Vec::new(),
        );
        assert!(confirmed);
        assert!(matches!(outcome, Outcome::NotReady(f) if f.code == "ready_timeout"));
    }

    #[test]
    fn owner_eof_after_ready_stops_the_whole_group() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s");
        let _listener = UnixListener::bind(&socket).unwrap();
        let pids = dir.path().join("pids");
        let (life, owner) = pipe();
        let script = format!(
            "sleep 60 & echo $! > {0}.tmp; mv {0}.tmp {0}; wait",
            pids.display()
        );
        let closer = {
            let pids = pids.clone();
            std::thread::spawn(move || {
                // Close the owner end only once the grandchild exists.
                while !pids.exists() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                // Long enough for the readiness probe to have run.
                std::thread::sleep(Duration::from_millis(300));
                drop(owner);
                fs::read_to_string(&pids)
                    .unwrap()
                    .trim()
                    .parse::<pid_t>()
                    .unwrap()
            })
        };
        let mut reply = Vec::new();
        let (outcome, confirmed) = supervise(
            spec(&script, &socket, life, Duration::from_secs(10)),
            &mut reply,
        );
        let grandchild = closer.join().unwrap();
        assert_eq!((outcome, confirmed), (Outcome::OwnerGone, true));
        assert!(String::from_utf8(reply).unwrap().contains("\"ready\""));
        assert!(gone(grandchild));
    }
}
