//! `nestlet daemon` on Windows, end to end: the real programs, laid out as an archive lays them
//! out. The other programs of the archive are placeholders, so no machine is started.
#![cfg(windows)]

use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    ptr::null_mut,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use nestlet_runtime::install;
use nestlet_vmm::sys;
use windows_sys::Win32::{
    Foundation::{
        ERROR_PIPE_BUSY, HANDLE_FLAG_INHERIT, HWND, LPARAM, SetHandleInformation, WAIT_OBJECT_0,
    },
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId, SendMessageW, WM_ENDSESSION,
        WM_QUERYENDSESSION,
    },
};

const MISSING_HYPERVISOR: &str = "the Windows Hypervisor Platform is not enabled: run `Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform` in PowerShell as administrator, then restart Windows; if it is enabled already, turn on virtualization in the firmware settings";

/// One test at a time: one of them lets every process it starts inherit a handle.
static TURN: Mutex<()> = Mutex::new(());

/// An installed archive, and a user of its own: state directory, pipe and `Run` key.
struct Rig {
    root: PathBuf,
    pipe: String,
    run_key: String,
    _directory: tempfile::TempDir,
    _turn: MutexGuard<'static, ()>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        // A test that failed leaves no host behind.
        let _ = self
            .command("nestlet.exe")
            .args(["daemon", "stop"])
            .output();
        let _ = Command::new("reg")
            .args(["delete", &format!(r"HKCU\{}", self.run_key), "/f"])
            .output();
    }
}

/// The program that was built for this test, or the one copied next to it where it runs elsewhere.
fn built(path: &str, name: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_file() {
        return path;
    }
    env::current_exe().unwrap().with_file_name(name)
}

/// What `command` printed and how it ended. It waits for the output to close, so a host that kept
/// it open would keep this waiting: that fails instead.
fn output(command: &mut Command) -> Output {
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(child.wait_with_output()));
    receiver
        .recv_timeout(Duration::from_secs(120))
        .expect("the command and its output end")
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The error of a command that has to fail.
fn refused(output: Output) -> String {
    let error = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{error}");
    error
}

impl Rig {
    fn new() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let directory = tempfile::tempdir().unwrap();
        let root = sys::canonicalize(directory.path()).unwrap();
        let own = format!(
            "nestlet-test-{}-{}",
            std::process::id(),
            NUMBER.fetch_add(1, Ordering::Relaxed)
        );
        let rig = Self {
            root,
            pipe: format!(r"\\.\pipe\{own}"),
            run_key: format!(r"Software\Nestlet\{own}"),
            _directory: directory,
            _turn: turn,
        };
        let bin = rig.path("bin");
        fs::create_dir(&bin).unwrap();
        for (program, name) in [
            (env!("CARGO_BIN_EXE_nestlet"), "nestlet.exe"),
            (env!("CARGO_BIN_EXE_nestletd"), "nestletd.exe"),
            (env!("CARGO_BIN_EXE_nestlet-signin"), "nestlet-signin.exe"),
        ] {
            // A link where both are on one drive: the debug programs are large.
            let (from, to) = (built(program, name), bin.join(name));
            fs::hard_link(&from, &to)
                .or_else(|_| fs::copy(&from, &to).map(drop))
                .unwrap();
        }
        for name in ["nestlet-net", "qemu-system-x86_64", "qemu-img", "mke2fs"] {
            fs::write(bin.join(format!("{name}.exe")), name).unwrap();
        }
        let qemu = rig.path(r"share\qemu");
        let guest = rig.path(r"share\nestlet\guest").join(install::VERSION);
        for (dir, names) in [
            (
                &qemu,
                &[
                    "bios-256k.bin",
                    "kvmvapic.bin",
                    "linuxboot_dma.bin",
                    "efi-virtio.rom",
                ][..],
            ),
            (&guest, &install::GUEST_FILES[..]),
        ] {
            fs::create_dir_all(dir).unwrap();
            for name in names {
                fs::write(dir.join(name), name).unwrap();
            }
        }
        // The embedded manifest pins the real release; these are unpublished placeholders.
        let files: Vec<_> = install::GUEST_FILES
            .iter()
            .map(|name| serde_json::json!({ "name": name, "size": 0, "sha256": "0".repeat(64) }))
            .collect();
        fs::write(
            rig.path("placeholder.json"),
            serde_json::json!({ "version": install::VERSION, "base_url": "http://127.0.0.1:1/", "files": files })
                .to_string(),
        )
        .unwrap();
        fs::create_dir_all(rig.path(r"local\nestlet")).unwrap();
        let tool = |name: &str| bin.join(name).display().to_string();
        rig.configure(
            &serde_json::json!({
                "backend": { "kind": "qemu", "qemu": tool("qemu-system-x86_64.exe"), "qemu_img": tool("qemu-img.exe") },
                "mkfs_ext4": tool("mke2fs.exe"),
                "nat": false,
            })
            .to_string(),
        );
        rig
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn configure(&self, json: &str) {
        fs::write(self.path(r"local\nestlet\host.json"), json).unwrap();
    }

    fn log_file(&self) -> PathBuf {
        self.path(r"local\nestlet\nestletd.log")
    }

    fn log(&self) -> String {
        fs::read_to_string(self.log_file()).unwrap_or_default()
    }

    /// `program` of the archive, or any other by its full path, as the user of this rig.
    fn command(&self, program: impl AsRef<Path>) -> Command {
        let mut command = Command::new(self.path("bin").join(program));
        command
            .env("LOCALAPPDATA", self.path("local"))
            .env("NESTLET_TEST_PIPE", &self.pipe)
            .env("NESTLET_TEST_RUN_KEY", &self.run_key)
            .env("NESTLET_TEST_HYPERVISOR", "present")
            .env("NESTLET_TEST_GUEST_MANIFEST", self.path("placeholder.json"))
            .env_remove("NESTLET_CONFIG")
            .env_remove("NESTLET_ENGINE")
            .stdin(Stdio::null());
        command
    }

    fn daemon(&self, args: &[&str]) -> Output {
        output(self.command("nestlet.exe").arg("daemon").args(args))
    }

    /// What `nestlet daemon` prints when it succeeds.
    fn ok(&self, args: &[&str]) -> String {
        let done = self.daemon(args);
        assert!(
            done.status.success(),
            "{args:?}: {}{}",
            stderr(&done),
            self.log()
        );
        String::from_utf8(done.stdout).unwrap()
    }

    fn assert_status(&self, state: &str) {
        assert_eq!(
            self.ok(&["status"]),
            format!("DAEMON  {state}\nSCOPE   User\n")
        );
    }

    /// The command of the sign-in entry, as `reg` reads it.
    fn signin_entry(&self) -> Option<String> {
        let found = Command::new("reg")
            .args([
                "query",
                &format!(r"HKCU\{}", self.run_key),
                "/v",
                "nestletd",
            ])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&found.stdout);
        let (_, command) = text.split_once("REG_SZ")?;
        Some(command.trim().to_owned())
    }

    /// The process that serves the pipe.
    fn pid(&self) -> Option<u32> {
        let pipe = loop {
            match fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.pipe)
            {
                Ok(pipe) => break pipe,
                // Between two clients, the one instance can still be taken.
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        };
        let mut pid = 0;
        // SAFETY: the pipe is open and only `pid` is written.
        assert_ne!(
            unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) },
            0
        );
        Some(pid)
    }

    fn host(&self) -> Process {
        Process::open(self.pid().expect("a host serves the pipe"))
    }
}

/// A process held open, so that its number stays its own.
struct Process {
    pid: u32,
    handle: OwnedHandle,
}

impl Process {
    fn open(pid: u32) -> Self {
        // SAFETY: opening a process has no preconditions.
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        assert!(!handle.is_null(), "{}", std::io::Error::last_os_error());
        // SAFETY: the call returned a handle that nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        Self { pid, handle }
    }

    fn exit_code(&self) -> u32 {
        // SAFETY: the handle is open.
        let ended = unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 10_000) };
        assert_eq!(ended, WAIT_OBJECT_0, "process {} still runs", self.pid);
        let mut code = 0;
        // SAFETY: the handle is open and only `code` is written.
        assert_ne!(
            unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) },
            0
        );
        code
    }
}

/// The window of the host `pid`, which Windows asks about the end of the session.
fn window_of(pid: u32) -> HWND {
    unsafe extern "system" fn find(window: HWND, search: LPARAM) -> i32 {
        // SAFETY: `search` points at the pair below, which outlives the enumeration.
        let search = unsafe { &mut *(search as *mut (u32, HWND)) };
        let mut owner = 0;
        let mut class = [0_u16; 32];
        // SAFETY: the calls write `owner` and at most the length of `class`.
        let length = unsafe {
            GetWindowThreadProcessId(window, &mut owner);
            GetClassNameW(window, class.as_mut_ptr(), class.len() as i32)
        };
        if owner == search.0 && String::from_utf16_lossy(&class[..length as usize]) == "nestletd" {
            search.1 = window;
            return 0;
        }
        1
    }
    let mut search: (u32, HWND) = (pid, null_mut());
    // SAFETY: the function has the signature asked for and `search` outlives the call.
    unsafe { EnumWindows(Some(find), &raw mut search as LPARAM) };
    assert!(!search.1.is_null(), "process {pid} has no window");
    search.1
}

#[test]
fn an_installed_host_runs_now_and_at_sign_in_and_every_command_reaches_it() {
    let rig = Rig::new();
    let installed = rig.ok(&["install"]);
    assert!(installed.contains("ok       host running"), "{installed}");
    assert!(installed.contains(&rig.pipe), "{installed}");
    let entry = format!("\"{}\"", rig.path(r"bin\nestlet-signin.exe").display());
    assert_eq!(rig.signin_entry(), Some(entry.clone()));
    rig.assert_status("RUNNING");
    let verbose = rig.ok(&["status", "--verbose"]);
    assert!(
        verbose.contains(&format!("PIPE    {}\n", rig.pipe)),
        "{verbose}"
    );
    assert!(verbose.contains(&format!("SIGNIN  {entry}\n")), "{verbose}");

    // Again: the host that runs is stopped, with the warning about its machines, and replaced.
    let first = rig.host();
    let again = rig.daemon(&["install"]);
    assert!(again.status.success(), "{}", stderr(&again));
    assert!(stderr(&again).contains("Warning:"), "{}", stderr(&again));
    assert_eq!(first.exit_code(), 0);
    assert_ne!(rig.pid(), Some(first.pid));

    let pid = rig.pid();
    assert_eq!(rig.ok(&["start"]), "Daemon started.\n");
    assert_eq!(rig.pid(), pid);

    let host = rig.host();
    assert_eq!(rig.ok(&["stop"]), "Daemon stopped.\n");
    assert_eq!(host.exit_code(), 0);
    assert_eq!(rig.pid(), None);
    rig.assert_status("STOPPED");
    assert!(
        rig.log().contains("every machine is destroyed or kept"),
        "{}",
        rig.log()
    );
    assert_eq!(rig.ok(&["stop"]), "Daemon stopped.\n");

    assert_eq!(rig.ok(&["start"]), "Daemon started.\n");
    let host = rig.host();
    assert_eq!(rig.ok(&["restart"]), "Daemon restarted.\n");
    assert_eq!(host.exit_code(), 0);
    rig.assert_status("RUNNING");
    assert!(
        rig.ok(&["logs"])
            .contains("stop requested: refusing new work")
    );
}

#[test]
fn a_start_with_piped_output_ends_at_once_and_the_host_gets_none_of_its_handles() {
    let rig = Rig::new();
    rig.ok(&["install"]);
    rig.ok(&["stop"]);
    let (mut reader, writer) = std::io::pipe().unwrap();
    // SAFETY: the handle is open.
    assert_ne!(
        unsafe {
            SetHandleInformation(
                writer.as_raw_handle(),
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            )
        },
        0
    );
    let began = Instant::now();
    rig.ok(&["start"]);
    assert!(began.elapsed() < Duration::from_secs(60));
    drop(writer);
    // The command inherited the other end of this pipe. If the host did too, it never closes.
    let (sender, closed) = mpsc::channel();
    thread::spawn(move || sender.send(reader.read_to_end(&mut Vec::new())));
    closed
        .recv_timeout(Duration::from_secs(10))
        .expect("the host holds a handle of the command")
        .unwrap();
    // The command has ended and the host still serves.
    rig.assert_status("RUNNING");
}

#[test]
fn the_sign_in_program_starts_the_host_and_has_no_console() {
    let rig = Rig::new();
    rig.ok(&["install"]);
    rig.ok(&["stop"]);
    let entry = rig.signin_entry().unwrap();
    let program = entry.trim_matches('"');
    // Windows gives a console window at sign-in to every program but one of the window subsystem.
    let image = fs::read(program).unwrap();
    let header = u32::from_le_bytes(image[0x3c..0x40].try_into().unwrap()) as usize;
    let subsystem = u16::from_le_bytes(image[header + 92..header + 94].try_into().unwrap());
    assert_eq!(subsystem, 2);
    let started = output(&mut rig.command(program));
    assert!(started.status.success(), "{}", stderr(&started));
    rig.assert_status("RUNNING");
}

#[test]
fn a_host_that_does_not_start_says_why() {
    let rig = Rig::new();
    rig.configure(r#"{"lease_ms":1}"#);
    let cause = "the host did not start: host lease out of range";
    let error = refused(rig.daemon(&["install"]));
    assert!(error.contains(cause), "{error}");
    let error = refused(rig.daemon(&["status"]));
    assert!(error.contains(cause), "{error}");
    // Stopped is what was asked for, so the old cause is gone.
    rig.ok(&["stop"]);
    rig.assert_status("STOPPED");
    // At sign-in nobody reads anything: the status still tells.
    assert!(
        !output(&mut rig.command("nestlet-signin.exe"))
            .status
            .success()
    );
    let error = refused(rig.daemon(&["status"]));
    assert!(error.contains(cause), "{error}");
}

#[test]
fn a_missing_hypervisor_is_refused_and_nothing_changes() {
    let rig = Rig::new();
    let without = |program: &str, args: &[&str]| {
        output(
            rig.command(program)
                .args(args)
                .env("NESTLET_TEST_HYPERVISOR", "missing"),
        )
    };
    let error = refused(without("nestlet.exe", &["daemon", "install"]));
    assert_eq!(error, format!("nestlet: {MISSING_HYPERVISOR}\n"));
    assert_eq!(rig.signin_entry(), None);
    assert_eq!(rig.pid(), None);
    assert!(!rig.log_file().exists());
    let error = refused(without("nestletd.exe", &[]));
    assert_eq!(error, format!("nestletd: {MISSING_HYPERVISOR}\n"));
}

#[test]
fn what_windows_does_not_have_or_cannot_use_is_refused() {
    let rig = Rig::new();
    for (args, said) in [
        (
            &["install", "--linger"][..],
            "--linger is not available on Windows",
        ),
        (
            &["install", "--assets", "x"],
            "--assets is not available on Windows",
        ),
        (
            &["start"],
            "no host is installed: run `nestlet daemon install`",
        ),
        (
            &["restart"],
            "no host is installed: run `nestlet daemon install`",
        ),
    ] {
        let error = refused(rig.daemon(args));
        assert!(error.contains(said), "{args:?}: {error}");
    }
    let error = refused(output(
        rig.command("nestlet.exe")
            .args(["daemon", "install"])
            .env("NESTLET_CONFIG", r"C:\host.json"),
    ));
    assert!(error.contains("unset NESTLET_CONFIG"), "{error}");
    for (arg, said) in [
        ("--system", "not available on Windows"),
        ("--managed", "usage:"),
    ] {
        let error = refused(output(rig.command("nestletd.exe").arg(arg)));
        assert!(error.contains(said), "{arg}: {error}");
    }
    rig.ok(&["install", "--no-units"]);
    assert_eq!(rig.signin_entry(), None);
    assert_eq!(rig.pid(), None);
    fs::remove_file(rig.path(r"bin\qemu-img.exe")).unwrap();
    let error = refused(rig.daemon(&["install"]));
    assert!(
        error.contains("qemu-img.exe is missing: run the installer again"),
        "{error}"
    );
}

#[test]
fn a_state_directory_others_can_change_is_refused_until_it_is_repaired_as_told() {
    let rig = Rig::new();
    // The second one is made by the host that the first round starts.
    for state in [rig.path(r"local\nestlet"), rig.path(r"local\nestlet\store")] {
        let opened = Command::new("icacls")
            .arg(&state)
            // The group of all users of this computer.
            .args(["/grant", "*S-1-5-32-545:(OI)(CI)M"])
            .output()
            .unwrap();
        assert!(opened.status.success(), "{}", stderr(&opened));
        let error = refused(rig.daemon(&["install"]));
        assert!(
            error.contains(&format!(
                "{} can be changed by other users",
                state.display()
            )),
            "{error}"
        );
        // The two commands of the message, typed as they are.
        let advice: Vec<_> = error.split('`').skip(1).step_by(2).collect();
        assert_eq!(advice.len(), 2, "{error}");
        for line in advice {
            let done = Command::new("cmd")
                .raw_arg("/c ")
                .raw_arg(line)
                .output()
                .unwrap();
            assert!(done.status.success(), "{line}: {}", stderr(&done));
        }
        rig.ok(&["install"]);
        rig.assert_status("RUNNING");
        rig.ok(&["stop"]);
    }
}

#[test]
fn a_second_host_leaves_the_first_alone() {
    let rig = Rig::new();
    rig.ok(&["install"]);
    let pid = rig.pid();
    let error = refused(output(&mut rig.command("nestletd.exe")));
    assert!(error.starts_with("nestletd: "), "{error}");
    assert_eq!(rig.pid(), pid);
    rig.assert_status("RUNNING");
}

#[test]
fn a_host_started_by_hand_stops_the_same_way() {
    let rig = Rig::new();
    let child = rig
        .command("nestletd.exe")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let began = Instant::now();
    while rig.pid() != Some(child.id()) {
        assert!(began.elapsed() < Duration::from_secs(30), "no host");
        thread::sleep(Duration::from_millis(100));
    }
    rig.assert_status("RUNNING");
    rig.ok(&["stop"]);
    let ended = child.wait_with_output().unwrap();
    let said = stderr(&ended);
    assert!(ended.status.success(), "{said}");
    assert!(said.contains("stop requested: refusing new work"), "{said}");
    assert!(
        said.contains("every machine is destroyed or kept"),
        "{said}"
    );
}

#[test]
fn a_session_that_ends_waits_until_the_host_has_stopped() {
    let rig = Rig::new();
    rig.ok(&["install"]);
    let host = rig.host();
    let window = window_of(host.pid);
    // Another program cancels the end of the session: the host goes on.
    // SAFETY: messages without pointers, to a window of a process that runs.
    unsafe {
        assert_eq!(SendMessageW(window, WM_QUERYENDSESSION, 0, 0), 1);
        SendMessageW(window, WM_ENDSESSION, 0, 0);
    }
    thread::sleep(Duration::from_secs(1));
    rig.assert_status("RUNNING");
    // SAFETY: as above.
    unsafe {
        assert_eq!(SendMessageW(window, WM_QUERYENDSESSION, 0, 0), 1);
        SendMessageW(window, WM_ENDSESSION, 1, 0);
    }
    // Windows may end the process as soon as the message returns: the machines are done by then.
    let log = rig.log();
    assert!(
        log.contains("Windows session ending: refusing new work"),
        "{log}"
    );
    assert!(log.contains("every machine is destroyed or kept"), "{log}");
    assert_eq!(host.exit_code(), 0);
    rig.assert_status("STOPPED");
}

#[test]
fn logs_show_the_end_of_the_log_and_follow_it_to_a_new_file() {
    let rig = Rig::new();
    let error = refused(rig.daemon(&["logs"]));
    assert!(error.contains("cannot read the host's log"), "{error}");
    let log = rig.log_file();
    fs::write(&log, "first\n").unwrap();
    assert_eq!(rig.ok(&["logs"]), "first\n");

    let mut follow = rig
        .command("nestlet.exe")
        .args(["daemon", "logs", "--follow"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (sender, lines) = mpsc::channel();
    let shown = BufReader::new(follow.stdout.take().unwrap());
    thread::spawn(move || {
        for line in shown.lines() {
            if sender.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let next = || lines.recv_timeout(Duration::from_secs(10)).expect("a line");
    assert_eq!(next(), "first");
    let mut writer = fs::OpenOptions::new().append(true).open(&log).unwrap();
    writeln!(writer, "second").unwrap();
    assert_eq!(next(), "second");
    // What a start does with a log past its bound, while the host still has a line to write.
    fs::rename(&log, log.with_extension("log.1")).unwrap();
    writeln!(writer, "third").unwrap();
    assert_eq!(next(), "third");
    fs::write(&log, "fourth\n").unwrap();
    assert_eq!(next(), "fourth");
    follow.kill().unwrap();
    follow.wait().unwrap();
}

#[test]
fn a_log_past_its_bound_is_put_aside_at_the_next_start() {
    let rig = Rig::new();
    let log = rig.log_file();
    fs::write(&log, "old\n".repeat(2 * 1024 * 1024)).unwrap();
    rig.ok(&["install"]);
    assert!(fs::metadata(&log).unwrap().len() < 1024 * 1024);
    assert_eq!(
        fs::metadata(log.with_extension("log.1")).unwrap().len(),
        8 * 1024 * 1024
    );
}
