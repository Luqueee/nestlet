//! Children that must die with the host, forked from one thread that lives as long as it.
//!
//! `PR_SET_PDEATHSIG` fires when the *thread* that forked the child exits, not the process. A
//! thread of a pool (tokio's blocking pool retires idle threads) would take a running QEMU
//! with it, so every such child is forked by the single `nestlet-spawner` thread, which only
//! ends with the process. If the host is killed, the kernel kills the children.
//!
//! On Windows a job object does it: see `sys::end_children_with_host`.

#[cfg(target_os = "linux")]
mod isolated;
#[cfg(target_os = "linux")]
pub use isolated::{Command as ProcessCommand, Owner as ProcessOwner};

use crate::sys::{self, OwnedFd, RawFd};
use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

/// The subprocess redirects used by Nestlet's machine tools.
pub enum ProcessRedirect {
    Null,
    Pipe,
    Fd(OwnedFd),
}

impl ProcessRedirect {
    fn host(self) -> Stdio {
        match self {
            Self::Null => Stdio::null(),
            Self::Pipe => Stdio::piped(),
            Self::Fd(fd) => Stdio::from(fd),
        }
    }
}

#[cfg(not(target_os = "linux"))]
#[derive(Debug)]
pub struct ProcessOwner;

#[cfg(not(target_os = "linux"))]
impl ProcessOwner {
    pub fn is_closing(&self) -> bool {
        false
    }

    pub fn kill(&self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "embedded subprocesses require Linux",
        ))
    }

    pub fn wait_all(&self, _timeout: std::time::Duration) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "embedded subprocesses require Linux",
        ))
    }
}

/// Spawn a known engine command with explicit redirects and inherited descriptors.
pub fn spawn_configured(
    owner: Option<&std::sync::Arc<ProcessOwner>>,
    mut command: Command,
    stdin: ProcessRedirect,
    stdout: ProcessRedirect,
    stderr: ProcessRedirect,
    inherit: &[RawFd],
    clear_environment: bool,
) -> io::Result<ManagedChild> {
    #[cfg(target_os = "linux")]
    {
        if let Some(owner) = owner {
            let mut configured = ProcessCommand::from_std(&command);
            if clear_environment {
                configured.environment.clear();
            }
            configured.stdin = stdin;
            configured.stdout = stdout;
            configured.stderr = stderr;
            configured.inherit.extend_from_slice(inherit);
            return spawn_embedded(owner, configured);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if owner.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "embedded subprocesses require Linux",
            ));
        }
        let _ = clear_environment;
        #[cfg(unix)]
        sys::close_others(&mut command, inherit);
        #[cfg(windows)]
        let _ = inherit;
    }
    command
        .stdin(stdin.host())
        .stdout(stdout.host())
        .stderr(stderr.host());
    spawn(command)
}

#[cfg(target_os = "linux")]
pub(crate) fn spawn_with_executable(
    owner: &std::sync::Arc<ProcessOwner>,
    command: &Command,
    executable: &std::fs::File,
    redirects: (ProcessRedirect, ProcessRedirect, ProcessRedirect),
    inherit: &[RawFd],
    clear_environment: bool,
) -> io::Result<ManagedChild> {
    let mut configured = ProcessCommand::from_std(command);
    configured.set_executable(executable.try_clone()?.into());
    if clear_environment {
        configured.environment.clear();
    }
    (configured.stdin, configured.stdout, configured.stderr) = redirects;
    configured.inherit.extend_from_slice(inherit);
    spawn_embedded(owner, configured)
}

#[derive(Debug)]
enum ChildKind {
    Host(Child),
    #[cfg(target_os = "linux")]
    Embedded(isolated::Child),
}

/// A child retained until its termination is confirmed.
#[derive(Debug)]
pub struct ManagedChild {
    inner: ChildKind,
}

impl ManagedChild {
    #[cfg(target_os = "linux")]
    fn embedded(child: isolated::Child) -> Self {
        Self {
            inner: ChildKind::Embedded(child),
        }
    }

    fn host(child: Child) -> Self {
        Self {
            inner: ChildKind::Host(child),
        }
    }

    pub fn id(&self) -> u32 {
        match &self.inner {
            ChildKind::Host(child) => child.id(),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.id(),
        }
    }

    pub fn kill(&mut self) -> io::Result<()> {
        match &mut self.inner {
            ChildKind::Host(child) => child.kill(),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.kill(),
        }
    }

    pub fn terminate(&mut self) -> io::Result<()> {
        match &mut self.inner {
            ChildKind::Host(child) => sys::terminate(child),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.terminate(),
        }
    }

    #[cfg(target_os = "linux")]
    /// Hand collection of an owned child to a temporary reaper after a bounded wait fails.
    pub fn defer_reap(&mut self) -> io::Result<()> {
        match &mut self.inner {
            ChildKind::Embedded(child) => child.defer_reap(),
            ChildKind::Host(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only an owned child may be reaped asynchronously",
            )),
        }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match &mut self.inner {
            ChildKind::Host(child) => child.try_wait(),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.try_wait(),
        }
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        match &mut self.inner {
            ChildKind::Host(child) => child.wait(),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.wait(),
        }
    }

    /// The exit status, or `None` when `timeout` passes first.
    pub(crate) fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        match &mut self.inner {
            ChildKind::Host(child) => {
                let started = Instant::now();
                let mut pause = Duration::from_millis(1);
                loop {
                    if let Some(status) = child.try_wait()? {
                        return Ok(Some(status));
                    }
                    let left = timeout.saturating_sub(started.elapsed());
                    if left.is_zero() {
                        return Ok(None);
                    }
                    thread::sleep(pause.min(left));
                    pause = (pause * 2).min(Duration::from_millis(10));
                }
            }
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.wait_timeout(timeout),
        }
    }

    pub fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        match &mut self.inner {
            ChildKind::Host(child) => child.stdout.take().map(|stream| Box::new(stream) as _),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.stdout.take().map(|stream| Box::new(stream) as _),
        }
    }

    pub fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        match &mut self.inner {
            ChildKind::Host(child) => child.stderr.take().map(|stream| Box::new(stream) as _),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.stderr.take().map(|stream| Box::new(stream) as _),
        }
    }

    pub fn wait_with_output(self) -> io::Result<Output> {
        match self.inner {
            ChildKind::Host(child) => child.wait_with_output(),
            #[cfg(target_os = "linux")]
            ChildKind::Embedded(child) => child.wait_with_output(),
        }
    }
}
use std::sync::LazyLock;
use std::sync::mpsc::{Sender, channel};
use std::thread;

struct PendingChild(Option<Child>);

impl Drop for PendingChild {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

type Job = (Command, Sender<io::Result<PendingChild>>);

static SPAWNER: LazyLock<io::Result<Sender<Job>>> = LazyLock::new(|| {
    sys::end_children_with_host()?;
    let (jobs, requests) = channel::<Job>();
    thread::Builder::new()
        .name("nestlet-spawner".into())
        .spawn(move || {
            for (mut command, reply) in requests {
                let child = command.spawn().map(|child| PendingChild(Some(child)));
                // Release the descriptors the command holds before the caller continues.
                drop(command);
                let _ = reply.send(child);
            }
        })?;
    Ok(jobs)
});

fn sender() -> io::Result<&'static Sender<Job>> {
    SPAWNER
        .as_ref()
        .map_err(|error| io::Error::new(error.kind(), error.to_string()))
}

/// Fail now, and not with the first machine, when children could outlive this process.
pub fn check_spawner() -> io::Result<()> {
    sender().map(drop)
}

#[cfg(target_os = "linux")]
pub fn spawn_embedded(
    owner: &std::sync::Arc<ProcessOwner>,
    command: ProcessCommand,
) -> io::Result<ManagedChild> {
    owner.spawn(command).map(ManagedChild::embedded)
}

/// Spawn `command` so that the child is killed when this process ends, however it ends.
#[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
pub fn spawn(mut command: Command) -> io::Result<ManagedChild> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let host = std::process::id() as libc::pid_t;
        // SAFETY: only prctl and getppid run between fork and exec; both are async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(
                    libc::PR_SET_PDEATHSIG,
                    libc::SIGKILL as libc::c_ulong,
                    0,
                    0,
                    0,
                ) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                // The host may have died before the signal was armed.
                if libc::getppid() != host {
                    return Err(io::Error::other("the host exited while starting the child"));
                }
                Ok(())
            });
        }
    }
    let (reply, answer) = channel();
    sender()?
        .send((command, reply))
        .map_err(|_| io::Error::other("the spawner thread ended"))?;
    answer
        .recv()
        .map_err(|_| io::Error::other("the spawner thread ended"))?
        .map(|mut child| ManagedChild::host(child.0.take().expect("pending child is present")))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn alive(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit(')')
                .next()
                .unwrap_or("")
                .trim_start()
                .starts_with('Z')
        })
    }

    fn sleeper() -> Command {
        let mut command = Command::new("/bin/sleep");
        command.arg("300");
        command
    }

    /// Wait for `pid` to end; a zombie of another parent counts as ended.
    fn gone_within(pid: u32, bound: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() < bound {
            if !alive(pid) {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn wait_timeout_returns_on_exit_or_when_the_time_passes() {
        let owner = std::sync::Arc::new(ProcessOwner::new(std::sync::Arc::new(())).unwrap());
        let embedded =
            |command: Command| spawn_embedded(&owner, ProcessCommand::from_std(&command)).unwrap();
        let start: [&dyn Fn(Command) -> ManagedChild; 2] =
            [&|command| spawn(command).unwrap(), &embedded];
        for start in start {
            let mut running = start(sleeper());
            let short = running.wait_timeout(Duration::from_millis(20)).unwrap();
            let zero = running.wait_timeout(Duration::ZERO).unwrap();
            running.kill().unwrap();
            running.wait().unwrap();
            assert_eq!((short, zero), (None, None));

            let mut command = Command::new("/bin/sleep");
            command.arg("0.1");
            let mut ending = start(command);
            let started = Instant::now();
            let status = ending.wait_timeout(Duration::from_secs(60)).unwrap();
            assert!(started.elapsed() < Duration::from_secs(30));
            assert!(status.expect("the child ended").success());
            assert_eq!(ending.wait_timeout(Duration::ZERO).unwrap(), status);
        }
    }

    #[test]
    fn child_outlives_the_thread_that_asked_for_it() {
        let mut child = thread::spawn(|| spawn(sleeper()).unwrap()).join().unwrap();
        thread::sleep(Duration::from_millis(300));
        let running = child.try_wait().unwrap().is_none();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(running, "the child ended with the thread that requested it");
    }

    #[test]
    fn abandoned_spawn_kills_and_reaps_the_child() {
        for drop_before_send in [true, false] {
            let child = sleeper().spawn().unwrap();
            let pid = child.id();
            let (reply, answer) = channel::<io::Result<PendingChild>>();
            if drop_before_send {
                drop(answer);
                let _ = reply.send(Ok(PendingChild(Some(child))));
            } else {
                assert!(reply.send(Ok(PendingChild(Some(child)))).is_ok());
                drop(answer);
            }
            assert!(gone_within(pid, Duration::from_secs(5)));
            let result =
                unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) };
            assert_eq!(result, -1, "the abandoned child was not reaped");
            assert_eq!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::ECHILD)
            );
        }
    }

    const PID_FILE: &str = "NESTLET_SPAWNER_TEST_PID_FILE";

    /// Body of the helper process of [`child_dies_with_its_process`]; does nothing otherwise.
    #[test]
    fn helper_process() {
        let Some(file) = std::env::var_os(PID_FILE) else {
            return;
        };
        let mut child = spawn(sleeper()).unwrap();
        std::fs::write(file, child.id().to_string()).unwrap();
        // Stays here until the parent test kills this process.
        child.wait().unwrap();
    }

    #[test]
    fn child_dies_with_its_process() {
        let dir = std::env::temp_dir().join(format!("nestlet-spawner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pid");
        let mut helper = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "spawner::tests::helper_process", "--nocapture"])
            .env(PID_FILE, &file)
            .spawn()
            .unwrap();
        let started = Instant::now();
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&file)
                .ok()
                .and_then(|t| t.parse().ok())
            {
                break pid;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "helper did not start"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert!(alive(pid));
        helper.kill().unwrap();
        helper.wait().unwrap();
        let ended = gone_within(pid, Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
        if !ended {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
        assert!(ended, "the child survived the death of its process");
    }
}
