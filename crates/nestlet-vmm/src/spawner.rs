//! Children that must die with the host, forked from one thread that lives as long as it.
//!
//! `PR_SET_PDEATHSIG` fires when the *thread* that forked the child exits, not the process. A
//! thread of a pool (tokio's blocking pool retires idle threads) would take a running QEMU
//! with it, so every such child is forked by the single `nestlet-spawner` thread, which only
//! ends with the process. If the host is killed, the kernel kills the children.

use std::io;
use std::process::{Child, Command};
use std::sync::LazyLock;
use std::sync::mpsc::{Sender, channel};
use std::thread;

type Job = (Command, Sender<io::Result<Child>>);

static SPAWNER: LazyLock<io::Result<Sender<Job>>> = LazyLock::new(|| {
    let (jobs, requests) = channel::<Job>();
    thread::Builder::new()
        .name("nestlet-spawner".into())
        .spawn(move || {
            for (mut command, reply) in requests {
                let child = command.spawn();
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

/// Spawn `command` so that the child is killed when this process ends, however it ends.
pub(crate) fn spawn(mut command: Command) -> io::Result<Child> {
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
        let mut command = Command::new("sleep");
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
    fn child_outlives_the_thread_that_asked_for_it() {
        let mut child = thread::spawn(|| spawn(sleeper()).unwrap()).join().unwrap();
        thread::sleep(Duration::from_millis(300));
        let running = child.try_wait().unwrap().is_none();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(running, "the child ended with the thread that requested it");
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
