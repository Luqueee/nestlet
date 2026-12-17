//! Private directories for what concurrent runs must not share (runner copies, binaries, logs).
//!
//! Each directory is `<parent>/<prefix>-<pid>-<nanos>-<n>` and is held by a `flock` for as long as
//! the process that made it or any runner started with `keep_alive` lives: they share one open file
//! description, so the lock outlives a coordinator killed by `SIGKILL` while a runner still works
//! in the directory. The kernel drops it when the last holder exits, so a later run removes exactly
//! the directories nobody holds and never one in use. The same check guards the normal cleanup.
//! A directory is created under a `.new-` name, locked, and only then renamed, so a sweep can never
//! see a directory that is not yet locked.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};

/// The open directory that carries the lock; `None` once this process let go of it.
type Slot = Arc<Mutex<Option<File>>>;

static LIVE: Mutex<Vec<(PathBuf, Slot)>> = Mutex::new(Vec::new());
/// The file that marks a directory as made by this module; a sweep removes nothing without it.
pub const MARKER: &str = ".nestlet-rig-rundir";

/// What the marker of the directory finally named `name` contains.
pub fn marker_for(name: &str) -> String {
    format!("nestlet-rig rundir v1\n{name}\n")
}

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A name no other process or call of this one produces.
pub fn unique() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

fn flock(file: &File, operation: libc::c_int) -> io::Result<()> {
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// An exclusive lock on `path` (created when missing) until the value is dropped or the process
/// dies. Blocks while another process holds it.
pub struct Lock(#[allow(dead_code)] File);

impl Lock {
    pub fn acquire(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        flock(&file, libc::LOCK_EX)?;
        Ok(Self(file))
    }
}

pub struct RunDir {
    path: PathBuf,
    lock: Slot,
}

impl RunDir {
    /// Creates a fresh directory under `parent` and removes the abandoned ones of the same `prefix`.
    pub fn create(parent: &Path, prefix: &str) -> io::Result<Self> {
        std::fs::create_dir_all(parent)?;
        sweep(parent, prefix);
        let name = format!("{prefix}-{}", unique());
        let building = parent.join(format!(".new-{name}"));
        let path = parent.join(&name);
        let made = (|| {
            std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
                .create(&building)?;
            let lock = File::open(&building)?;
            flock(&lock, libc::LOCK_EX)?;
            std::fs::write(building.join(MARKER), marker_for(&name))?;
            std::fs::rename(&building, &path)?;
            Ok(lock)
        })();
        match made {
            Ok(lock) => {
                let lock: Slot = Arc::new(Mutex::new(Some(lock)));
                LIVE.lock()
                    .expect("live dirs")
                    .push((path.clone(), lock.clone()));
                Ok(Self { path, lock })
            }
            Err(error) => {
                let _ = std::fs::remove_dir_all(&building);
                Err(error)
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        LIVE.lock()
            .expect("live dirs")
            .retain(|(p, _)| p != &self.path);
        release(&self.path, &self.lock);
    }
}

/// Lets go of this process's hold and removes the directory unless a runner still holds it (then
/// the sweep of a later run removes it once the runner is gone).
fn release(path: &Path, slot: &Slot) {
    drop(slot.lock().expect("lock slot").take());
    remove_if_unheld(path);
}

/// Removes `path` when it carries a valid marker (made by this module, naming itself or its
/// `.new-` form) and nothing holds its lock. Anything else is somebody else's and stays.
fn remove_if_unheld(path: &Path) {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let name = name.strip_prefix(".new-").unwrap_or(&name);
    let owned = std::fs::read_to_string(path.join(MARKER)).is_ok_and(|m| m == marker_for(name));
    if !owned {
        return;
    }
    let Ok(dir) = File::open(path) else { return };
    if flock(&dir, libc::LOCK_EX | libc::LOCK_NB).is_ok() {
        // `remove_dir_all` unlinks symlinks (the shared node_modules) without following them.
        let _ = std::fs::remove_dir_all(path);
    }
}

/// Makes `command`'s process hold the lock of every live `RunDir` of this process that contains one
/// of `used` until it exits (and, as they inherit it, its descendants): use it for the runners that
/// work inside them. Other children, and runners of other directories, do not inherit the
/// descriptor, so they cannot pin a directory.
pub fn keep_alive(command: &mut std::process::Command, used: &[&Path]) {
    hold(command, |dir| used.iter().any(|p| p.starts_with(dir)));
}

/// `keep_alive` for a command that may use any path of the run (guest preparation, rsync).
pub fn keep_alive_all(command: &mut std::process::Command) {
    hold(command, |_| true);
}

fn hold(command: &mut std::process::Command, wanted: impl Fn(&Path) -> bool) {
    use std::os::unix::process::CommandExt;
    let fds: Vec<libc::c_int> = LIVE
        .lock()
        .expect("live dirs")
        .iter()
        .filter(|(dir, _)| wanted(dir))
        .filter_map(|(_, slot)| {
            slot.lock()
                .expect("lock slot")
                .as_ref()
                .map(AsRawFd::as_raw_fd)
        })
        .collect();
    // SAFETY: only fcntl runs between fork and exec.
    unsafe {
        command.pre_exec(move || {
            for fd in &fds {
                let flags = libc::fcntl(*fd, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(*fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                }
            }
            Ok(())
        });
    }
}

/// Removes the directories of `prefix` whose owner is gone.
fn sweep(parent: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let wanted = format!("{prefix}-");
    let unfinished = format!(".new-{wanted}");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&wanted) || name.starts_with(&unfinished) {
            remove_if_unheld(&entry.path());
        }
    }
}

static WAKE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(signal: libc::c_int) {
    // async-signal-safe: one byte to the thread that does the cleanup
    let byte = signal as u8;
    unsafe { libc::write(WAKE.load(Ordering::Relaxed), (&raw const byte).cast(), 1) };
}

/// On SIGTERM, SIGINT or SIGHUP removes every live `RunDir` of this process that no runner holds and then dies of that
/// signal as it would have. (`SIGKILL` cannot be caught: the next run's sweep removes those.)
pub fn cleanup_on_signals() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut fds = [0; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return;
        }
        WAKE.store(fds[1], Ordering::Relaxed);
        let reader = fds[0];
        std::thread::spawn(move || {
            let mut byte = 0u8;
            loop {
                let n = unsafe { libc::read(reader, (&raw mut byte).cast(), 1) };
                if n == 1 {
                    break;
                }
                if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    return;
                }
            }
            for (path, slot) in LIVE.lock().expect("live dirs").iter() {
                release(path, slot);
            }
            unsafe {
                libc::signal(byte as libc::c_int, libc::SIG_DFL);
                libc::kill(libc::getpid(), byte as libc::c_int);
            }
        });
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            unsafe { libc::signal(signal, on_signal as *const () as usize) };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rig-rundir.{}.{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// A directory as a killed run leaves it: marked, with nobody holding its lock.
    pub(super) fn abandoned(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let final_name = name.strip_prefix(".new-").unwrap_or(name);
        std::fs::write(dir.join(MARKER), marker_for(final_name)).unwrap();
        dir
    }

    /// Sweeps `root` until `path` is gone (a concurrent fork of this test process can briefly hold it).
    pub(super) fn gone(root: &Path, path: &Path) -> bool {
        for _ in 0..100 {
            let _sweeper = RunDir::create(root, "run").unwrap();
            if !path.exists() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn removal_never_follows_a_symlink_into_a_shared_tree() {
        let shared = parent("shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("keep"), "x").unwrap();
        let root = parent("link");
        let dir = RunDir::create(&root, "run").unwrap();
        std::os::unix::fs::symlink(&shared, dir.path().join("node_modules")).unwrap();
        let path = dir.path().to_owned();
        drop(dir);
        // Another test's fork may hold the directory for an instant: a later sweep finishes it.
        assert!(gone(&root, &path));
        assert!(shared.join("keep").exists());
        std::fs::remove_dir_all(shared).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_sweep_removes_a_marked_interrupted_creation_and_never_an_unmarked_directory() {
        let root = parent("unfinished");
        std::fs::create_dir_all(&root).unwrap();
        let marked = abandoned(&root, ".new-run-1-1-1");
        // Same names, no marker (killed before it was written, or somebody else's data).
        let unmarked = root.join(".new-run-2-2-2");
        let foreign = root.join("run-3-3-3");
        let wrong = abandoned(&root, "run-4-4-4");
        std::fs::write(wrong.join(MARKER), marker_for("run-9-9-9")).unwrap();
        for dir in [&unmarked, &foreign] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("data"), "x").unwrap();
        }
        let _next = RunDir::create(&root, "run").unwrap();
        assert!(!marked.exists());
        assert!(unmarked.join("data").exists() && foreign.join("data").exists() && wrong.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_sweep_removes_only_directories_nobody_holds() {
        let root = parent("sweep");
        let live = RunDir::create(&root, "run").unwrap();
        // What a SIGKILLed run leaves: a directory whose owner (and so its lock) is gone.
        let dead = abandoned(&root, "run-1-1-1");
        std::fs::create_dir_all(root.join("other-1")).unwrap();
        let next = RunDir::create(&root, "run").unwrap();
        assert!(!dead.exists());
        assert!(live.path().exists() && next.path().exists());
        assert!(root.join("other-1").exists(), "another prefix is not ours");
        assert_ne!(live.path(), next.path());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod survivors {
    use super::tests::gone;
    use super::*;
    use std::process::{Command, Stdio};

    const ROLE: &str = "RIG_RUNDIR_COORDINATOR";

    /// Re-run as the coordinator of the test below: makes a directory, starts a runner in it with
    /// `keep_alive`, reports both and waits to be killed.
    #[test]
    fn coordinator_role() {
        let Some(root) = std::env::var_os(ROLE) else {
            return;
        };
        let dir = RunDir::create(Path::new(&root), "run").unwrap();
        let mut runner = Command::new("sleep");
        runner.arg("60").stdout(Stdio::null());
        keep_alive(&mut runner, &[dir.path()]);
        let runner = runner.spawn().unwrap();
        // Announced through a file: libtest's own output lines are not a protocol.
        let note = Path::new(&root).join("ready.tmp");
        std::fs::write(&note, format!("{} {}", dir.path().display(), runner.id())).unwrap();
        std::fs::rename(note, Path::new(&root).join("ready")).unwrap();
        let _runner = runner;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }

    /// Longest a test waits for another process.
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

    /// Ends the coordinator and its runner (pid when known) even when an assertion fails.
    struct Killing(std::process::Child, i32);

    impl Drop for Killing {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            if self.1 > 0 {
                unsafe { libc::kill(self.1, libc::SIGKILL) };
            }
        }
    }

    #[test]
    fn a_runner_keeps_its_directory_after_the_coordinator_is_killed() {
        let started = std::time::Instant::now();
        let root = std::env::temp_dir().join(format!("rig-rundir.{}.survive", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut coordinator = Killing(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "rundir::survivors::coordinator_role",
                    "--nocapture",
                ])
                .env(ROLE, &root)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
            0,
        );
        let ready = loop {
            if let Ok(text) = std::fs::read_to_string(root.join("ready")) {
                break text;
            }
            assert!(started.elapsed() < LIMIT, "the coordinator never reported");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let (dir, runner) = ready.rsplit_once(' ').unwrap();
        let (dir, runner): (PathBuf, i32) = (dir.into(), runner.parse().unwrap());
        coordinator.1 = runner;
        coordinator.0.kill().unwrap();
        coordinator.0.wait().unwrap();
        // The coordinator is gone; its runner still works in the directory.
        let _next = RunDir::create(&root, "run").unwrap();
        assert!(
            dir.exists(),
            "a sweep removed the directory of a live runner"
        );
        unsafe { libc::kill(runner, libc::SIGKILL) };
        for _ in 0..100 {
            let _sweeper = RunDir::create(&root, "run").unwrap();
            if !dir.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!dir.exists(), "nobody holds it any more");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_normal_cleanup_leaves_a_directory_a_runner_still_works_in() {
        let root = std::env::temp_dir().join(format!("rig-rundir.{}.drop", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = RunDir::create(&root, "run").unwrap();
        let path = dir.path().to_owned();
        let mut runner = Command::new("sleep");
        runner.arg("60");
        keep_alive(&mut runner, &[&path]);
        let mut runner = runner.spawn().unwrap();
        drop(dir);
        assert!(path.exists(), "removed under a live runner");
        runner.kill().unwrap();
        runner.wait().unwrap();
        assert!(gone(&root, &path));
        std::fs::remove_dir_all(root).unwrap();
    }
}
