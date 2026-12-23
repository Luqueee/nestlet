//! Backstop for a host that died without its children: instance directories record the machine
//! process, and the next host to look kills what the record still proves is that process.
//!
//! The spawner already asks the kernel to kill a machine with its host. This covers what that
//! cannot: a machine started by a host that predates it, or a kernel that did not deliver it.
//! A process is identified by its pid *and* its start time (`/proc/<pid>/stat`, field 22), so a
//! recycled pid is never signalled.
//!
//! Only on Linux: elsewhere no directory has a record, so nothing is claimed and nothing reaped.

#[cfg(target_os = "linux")]
use crate::ManagedChild;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

/// File of an instance directory: `<host pid> <host start>`, plus ` <machine pid> <machine start>`
/// once a machine runs in it, and the same pair again for its `passt`, if it has one.
const RECORD: &str = "machine.owner";
const GONE_TIMEOUT: Duration = Duration::from_secs(5);

/// `(pid, start)` of a process, as `/proc` reports it.
type Identity = (u32, u64);

/// State and start time of `pid`; `None` once it no longer exists.
fn stat(pid: u32) -> io::Result<Option<(char, u64)>> {
    let text = match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // The command name may hold spaces and parentheses; the fields follow its last `)`.
    let fields: Vec<&str> = text
        .rfind(')')
        .and_then(|end| text.get(end + 1..))
        .map_or_else(Vec::new, |rest| rest.split_whitespace().collect());
    // After the name: state is field 3, start time field 22.
    let parsed = fields
        .first()
        .and_then(|state| state.chars().next())
        .zip(fields.get(19).and_then(|start| start.parse().ok()));
    parsed
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable /proc stat"))
}

/// Whether the process `identity` names is still running (a zombie is not).
fn running((pid, start): Identity) -> io::Result<bool> {
    Ok(matches!(stat(pid)?, Some((state, at)) if at == start && !matches!(state, 'Z' | 'X')))
}

fn identity(pid: u32) -> io::Result<Identity> {
    stat(pid)?
        .map(|(_, start)| (pid, start))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "process already ended"))
}

static HOST: LazyLock<io::Result<Identity>> = LazyLock::new(|| identity(std::process::id()));

fn write_record(dir: &Path, text: String) -> io::Result<()> {
    let staged = dir.join(format!("{RECORD}.tmp"));
    fs::write(&staged, text)?;
    fs::rename(staged, dir.join(RECORD))
}

fn host_record() -> io::Result<String> {
    let (host, start) = HOST
        .as_ref()
        .map_err(|error| io::Error::new(error.kind(), error.to_string()))?;
    Ok(format!("{host} {start}"))
}

/// Mark the instance directory `dir` as this host's, before anything runs in it: if the host
/// dies, the next one removes it.
pub fn claim(dir: &Path) -> io::Result<()> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    write_record(dir, format!("{}\n", host_record()?))
}

/// Record `child`, a machine of this host, and its `passt` in the instance directory `dir`.
#[cfg(target_os = "linux")]
pub(crate) fn record(
    child: &ManagedChild,
    passt: Option<&ManagedChild>,
    dir: &Path,
) -> io::Result<()> {
    let mut text = host_record()?;
    for child in std::iter::once(child).chain(passt) {
        let (pid, start) = identity(child.id())?;
        text.push_str(&format!(" {pid} {start}"));
    }
    text.push('\n');
    write_record(dir, text)
}

/// The recorded host and the processes it started in the directory.
fn read_record(dir: &Path) -> Option<(Identity, Vec<Identity>)> {
    let text = fs::read_to_string(dir.join(RECORD)).ok()?;
    let numbers = text
        .split_whitespace()
        .map(|number| number.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let id = |pid: u64, start| Some((u32::try_from(pid).ok()?, start));
    if numbers.len() < 2 || numbers.len() % 2 != 0 {
        return None;
    }
    let mut pairs = numbers.chunks(2).map(|pair| id(pair[0], pair[1]));
    let host = pairs.next()??;
    Some((host, pairs.collect::<Option<Vec<_>>>()?))
}

/// For every instance directory in `root` whose recorded host is gone: kill the recorded
/// machine and its passt if they are still those processes, then remove the directory. A
/// directory with no record, of a live host, or whose processes cannot be confirmed ended is left
/// alone. Returns how many processes it killed.
pub fn reap_dead_hosts(root: &Path) -> io::Result<usize> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(0);
        }
        Err(error) => return Err(error),
    };
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut killed = 0;
    for entry in entries {
        let dir = entry?.path();
        let Some((host, children)) = read_record(&dir) else {
            continue;
        };
        // Unknown counts as alive: only a proven-gone host loses its machines.
        if running(host).unwrap_or(true) {
            continue;
        }
        let mut ended = true;
        for child in children {
            if running(child).unwrap_or(true) {
                // SAFETY: plain signal to a process just verified by pid and start time.
                #[cfg(target_os = "linux")]
                if unsafe { libc::kill(child.0 as libc::pid_t, libc::SIGKILL) } == 0 {
                    killed += 1;
                }
                let started = Instant::now();
                while running(child).unwrap_or(true) && started.elapsed() <= GONE_TIMEOUT {
                    thread::sleep(Duration::from_millis(10));
                }
                ended &= !running(child).unwrap_or(true);
            }
        }
        if !ended {
            continue;
        }
        match fs::remove_dir_all(&dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(killed)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::{Child, Command};

    fn sleeper() -> Child {
        Command::new("sleep").arg("300").spawn().unwrap()
    }

    fn instance(root: &Path, name: &str, host: Identity, machine: Identity) -> std::path::PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(RECORD),
            format!("{} {} {} {}\n", host.0, host.1, machine.0, machine.1),
        )
        .unwrap();
        dir
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("nestlet-orphans-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// A pid that names no process: a child that already ended.
    fn dead_host() -> Identity {
        let mut done = sleeper();
        let host = identity(done.id()).unwrap();
        done.kill().unwrap();
        done.wait().unwrap();
        host
    }

    #[test]
    fn kills_the_machine_of_a_dead_host_only_when_the_start_time_matches() {
        let root = scratch("match");
        let mut matching = sleeper();
        let mut recycled = sleeper();
        let (pid, start) = identity(matching.id()).unwrap();
        let (other, other_start) = identity(recycled.id()).unwrap();
        let host = dead_host();
        let killed = instance(&root, "killed", host, (pid, start));
        let kept = instance(&root, "kept", host, (other, other_start + 1));
        assert_eq!(reap_dead_hosts(&root).unwrap(), 1);
        assert!(matching.wait().is_ok_and(|status| !status.success()));
        assert!(
            recycled.try_wait().unwrap().is_none(),
            "a different process was killed"
        );
        assert!(!killed.exists());
        // The recorded machine is no longer that process, so there is nothing left to kill.
        assert!(!kept.exists());
        recycled.kill().unwrap();
        recycled.wait().unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_passt_of_a_dead_host_dies_with_its_machine_and_only_when_its_start_time_matches() {
        let root = scratch("passt");
        let (mut machine, mut passt, mut recycled) = (sleeper(), sleeper(), sleeper());
        let (m, p, r) = (
            identity(machine.id()).unwrap(),
            identity(passt.id()).unwrap(),
            identity(recycled.id()).unwrap(),
        );
        let host = dead_host();
        let dir = root.join("m");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(RECORD),
            format!("{} {} {} {} {} {}\n", host.0, host.1, m.0, m.1, p.0, p.1),
        )
        .unwrap();
        let other = root.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(
            other.join(RECORD),
            format!("{} {} {} {}\n", host.0, host.1, r.0, r.1 + 1),
        )
        .unwrap();
        assert_eq!(reap_dead_hosts(&root).unwrap(), 2);
        assert!(machine.wait().is_ok_and(|status| !status.success()));
        assert!(passt.wait().is_ok_and(|status| !status.success()));
        assert!(recycled.try_wait().unwrap().is_none());
        assert!(!dir.exists() && !other.exists());
        recycled.kill().unwrap();
        recycled.wait().unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_claimed_directory_of_a_dead_host_is_removed_and_one_of_a_live_host_kept() {
        let root = scratch("claimed");
        let (dead, live) = (root.join("dead"), root.join("live"));
        fs::create_dir_all(&dead).unwrap();
        fs::create_dir_all(&live).unwrap();
        claim(&live).unwrap();
        let (host, start) = dead_host();
        fs::write(dead.join(RECORD), format!("{host} {start}\n")).unwrap();
        assert_eq!(reap_dead_hosts(&root).unwrap(), 0);
        assert!(!dead.exists());
        assert!(live.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn leaves_the_machine_of_a_live_host_alone() {
        let root = scratch("live");
        let mut machine = sleeper();
        let host = identity(std::process::id()).unwrap();
        let dir = instance(&root, "live", host, identity(machine.id()).unwrap());
        assert_eq!(reap_dead_hosts(&root).unwrap(), 0);
        assert!(machine.try_wait().unwrap().is_none());
        assert!(dir.exists());
        machine.kill().unwrap();
        machine.wait().unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_pid_recycled_for_the_host_does_not_keep_its_machine_alive() {
        let root = scratch("recycled");
        let mut machine = sleeper();
        let (pid, start) = identity(std::process::id()).unwrap();
        // The live process has the recorded pid but another start time: the host is gone.
        instance(
            &root,
            "dead",
            (pid, start + 1),
            identity(machine.id()).unwrap(),
        );
        assert_eq!(reap_dead_hosts(&root).unwrap(), 1);
        assert!(machine.wait().is_ok_and(|status| !status.success()));
        fs::remove_dir_all(&root).unwrap();
    }
}
