//! `nestlet daemon` on Windows: the host starts when the user signs in, from a value under their
//! `Run` key that names `nestlet-signin.exe`, which starts it without a window.

use std::{
    env,
    ffi::{OsStr, c_void},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    mem::zeroed,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use nestlet_vmm::sys;
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, HANDLE_FLAG_INHERIT,
        SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW},
        Threading::{
            CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CreateProcessW,
            DeleteProcThreadAttributeList, EVENT_MODIFY_STATE, EXTENDED_STARTUPINFO_PRESENT,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenEventW,
            OpenProcess, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, STARTF_USESTDHANDLES, STARTUPINFOEXW, SetEvent,
            TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

use super::args::InstallOptions;
use crate::{host_grpc::SHUTDOWN_BOUND, hypervisor, install, pipe};

type Outcome = Result<u8, Box<dyn std::error::Error>>;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "nestletd";
/// Windows starts no longer command line from the `Run` key.
const RUN_COMMAND_MAX: usize = 260;
/// How long a started host may take to answer: it verifies the guest files first.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a host that was told to stop may take before it is ended. Above its own bound.
const EXIT_TIMEOUT: Duration = Duration::from_secs(SHUTDOWN_BOUND.as_secs() + 20);
/// A host that runs takes a connection at once.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// A log past this size is kept as `nestletd.log.1` at the next start, and a new one begins.
const LOG_LIMIT: u64 = 4 * 1024 * 1024;
/// What `logs` shows before it follows.
const LOG_LINES: usize = 200;

pub(super) async fn setup(options: &InstallOptions) -> Outcome {
    if options.linger {
        return Err(
            "--linger is not available on Windows: the host runs while you are signed in".into(),
        );
    }
    if options.assets.is_some() {
        return Err(
            "--assets is not available on Windows: the guest files come with the program".into(),
        );
    }
    refuse_config_variable()?;
    println!(
        "nestlet daemon install (nestlet {})",
        install::build_version()
    );
    install::check_engine()?;
    println!("ok       program and guest files verified");
    hypervisor::check()?;
    if options.no_units {
        println!("skipped  sign-in entry (--no-units): run `nestletd`");
        return Ok(0);
    }
    let program = install::beside("nestlet-signin")?;
    let command = format!("\"{}\"", program.display());
    if command.len() > RUN_COMMAND_MAX {
        return Err(format!(
            "Windows cannot start {command} at sign-in: it is longer than {RUN_COMMAND_MAX} characters. Install Nestlet in a shorter path."
        )
        .into());
    }
    let socket = install::default_socket()?;
    if let Some(pid) = server(&socket).await? {
        super::warn_machines();
        end(pid)?;
    }
    set_signin_entry(&command)?;
    start(&socket).await?;
    println!("ok       host running, and at each sign-in: {command}");
    println!(
        "ok       pipe, NESTLET_SOCKET for the SDKs: {}",
        socket.display()
    );
    println!("nestlet daemon install done: `nestlet run -it alpine /bin/sh`");
    Ok(0)
}

/// `nestlet daemon <action>`.
pub(super) async fn run(action: &str, verbose: bool, follow: bool) -> Outcome {
    let socket = install::default_socket()?;
    let done = match action {
        "status" => return status(&socket, verbose).await,
        "logs" => {
            logs(follow)?;
            return Ok(0);
        }
        "stop" => {
            super::warn_machines();
            stop(&socket).await?;
            "stopped"
        }
        "start" | "restart" => {
            if signin_entry()?.is_none() {
                return Err("no host is installed: run `nestlet daemon install`".into());
            }
            refuse_config_variable()?;
            let restart = action == "restart";
            if restart {
                super::warn_machines();
                stop(&socket).await?;
            }
            start(&socket).await?;
            if restart { "restarted" } else { "started" }
        }
        _ => return Err("unknown daemon action".into()),
    };
    println!("Daemon {done}.");
    Ok(0)
}

/// What `nestlet-signin.exe` does: `nestlet daemon start` with nobody to tell, so why it failed is
/// left for `nestlet daemon status`.
pub async fn start_at_signin() -> io::Result<()> {
    let socket = install::default_socket()?;
    let started = start(&socket).await;
    let cause = install::start_error_file(&socket);
    if let Err(error) = &started
        && install::read_start_error(&cause).is_none()
    {
        install::write_start_error(&cause, &error.to_string())?;
    }
    started
}

/// A host started at sign-in gets none of the variables of this terminal.
fn refuse_config_variable() -> io::Result<()> {
    if env::var_os("NESTLET_CONFIG").is_none_or(|value| value.is_empty()) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "NESTLET_CONFIG is set, and the host that starts at sign-in does not read the variables of this terminal: put the configuration in {} and unset NESTLET_CONFIG",
            install::config_home()?.join(r"nestlet\host.json").display()
        ),
    ))
}

async fn status(socket: &Path, verbose: bool) -> Outcome {
    let state = match server(socket).await? {
        Some(_) => "RUNNING",
        None => match install::read_start_error(&install::start_error_file(socket)) {
            Some(cause) => return Err(format!("the host did not start: {cause}").into()),
            None => "STOPPED",
        },
    };
    println!("DAEMON  {state}\nSCOPE   User");
    if verbose {
        println!("PIPE    {}", socket.display());
        let entry = signin_entry()?.unwrap_or_else(|| "none".into());
        println!("SIGNIN  {entry}");
    }
    Ok(0)
}

/// The process that serves `socket`, or none when no host is there.
async fn server(socket: &Path) -> io::Result<Option<u32>> {
    let connected = tokio::time::timeout(CONNECT_TIMEOUT, pipe::connect(socket))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "the host at {} does not answer: try again, or end nestletd.exe in Task Manager",
                    socket.display()
                ),
            )
        })?;
    let connection = match connected {
        Ok(connection) => connection,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut pid = 0;
    // SAFETY: the pipe is open and only `pid` is written.
    check(unsafe { GetNamedPipeServerProcessId(connection.as_raw_handle(), &mut pid) })?;
    Ok(Some(pid))
}

/// Start the host and wait until it answers at `socket`; one that does already is left as it is.
async fn start(socket: &Path) -> io::Result<()> {
    if server(socket).await?.is_some() {
        return Ok(());
    }
    let cause = install::start_error_file(socket);
    let _ = fs::remove_file(&cause);
    let (host, pid) = spawn()?;
    let deadline = Instant::now() + START_TIMEOUT;
    // Only the process just started: one that ends must not pass for another that answers.
    while server(socket).await.ok().flatten() != Some(pid) {
        if ended(&host, Duration::ZERO)? || Instant::now() > deadline {
            return Err(io::Error::other(match install::read_start_error(&cause) {
                Some(cause) => format!("the host did not start: {cause}"),
                None => format!(
                    "the host does not answer at {}: see `nestlet daemon logs`",
                    socket.display()
                ),
            }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

fn log_file() -> io::Result<PathBuf> {
    Ok(install::state_dir()?.join("nestletd.log"))
}

/// Start the host next to this program with no window, its output in the log. It gets none of the
/// handles of this process, so that it keeps no terminal or pipe of the caller open.
fn spawn() -> io::Result<(OwnedHandle, u32)> {
    let program = install::beside("nestletd")?;
    let state = install::state_dir()?;
    sys::create_private_dir_all(&state)?;
    let path = log_file()?;
    if fs::metadata(&path).is_ok_and(|log| log.len() > LOG_LIMIT) {
        fs::rename(&path, path.with_extension("log.1"))?;
    }
    let log = OpenOptions::new().append(true).create(true).open(&path)?;
    let input = File::open("NUL")?;
    let inherited = [input.as_raw_handle(), log.as_raw_handle()];
    for handle in inherited {
        // SAFETY: the handle is open.
        check(unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
    }

    let mut size = 0;
    // SAFETY: asks for the size of a list of one attribute; nothing else is written.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    // In words, for the alignment of what it holds.
    let mut list = vec![0_usize; size.div_ceil(size_of::<usize>())];
    let attributes: LPPROC_THREAD_ATTRIBUTE_LIST = list.as_mut_ptr().cast();
    // SAFETY: `list` has the size asked for, and `inherited` outlives it.
    unsafe {
        check(InitializeProcThreadAttributeList(
            attributes, 1, 0, &mut size,
        ))?;
        check(UpdateProcThreadAttribute(
            attributes,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherited.as_ptr().cast::<c_void>(),
            size_of_val(&inherited),
            null_mut(),
            null(),
        ))?;
    }
    // SAFETY: plain data, filled below.
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherited[0];
    startup.StartupInfo.hStdOutput = inherited[1];
    startup.StartupInfo.hStdError = inherited[1];
    startup.lpAttributeList = attributes;
    let application = wide(program.as_os_str());
    let mut command = wide(format!("\"{}\" --signin", program.display()).as_ref());
    let directory = wide(state.as_os_str());
    let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | EXTENDED_STARTUPINFO_PRESENT;
    // Out of the job of the terminal or ssh session, which would end it with the job; where the
    // job does not allow that, inside it.
    let mut breakaway = CREATE_BREAKAWAY_FROM_JOB;
    let created = loop {
        // SAFETY: plain data, written by the call.
        let mut created: PROCESS_INFORMATION = unsafe { zeroed() };
        // SAFETY: the strings end in NUL and the command line is writable; the handles in the
        // list are open and inheritable.
        let started = check(unsafe {
            CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                flags | breakaway,
                null(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut created,
            )
        });
        match started {
            Ok(()) => break Ok(created),
            Err(error)
                if breakaway != 0 && error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) =>
            {
                breakaway = 0;
            }
            Err(error) => break Err(error),
        }
    };
    // SAFETY: the list was initialized and is not used again.
    unsafe { DeleteProcThreadAttributeList(attributes) };
    let created = created.map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot start {}: {error}", program.display()),
        )
    })?;
    // SAFETY: the call returned two handles that nothing else owns.
    let (process, _) = unsafe {
        (
            OwnedHandle::from_raw_handle(created.hProcess),
            OwnedHandle::from_raw_handle(created.hThread),
        )
    };
    Ok((process, created.dwProcessId))
}

fn ended(process: &OwnedHandle, within: Duration) -> io::Result<bool> {
    // SAFETY: the handle is open.
    match unsafe { WaitForSingleObject(process.as_raw_handle(), within.as_millis() as u32) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Stop the host, if one runs.
async fn stop(socket: &Path) -> io::Result<()> {
    if let Some(pid) = server(socket).await? {
        end(pid)?;
    }
    // What a failed shutdown left is no failed start.
    let _ = fs::remove_file(install::start_error_file(socket));
    Ok(())
}

/// Ask the host of process `pid` to stop its machines and end, and end it if it has not in
/// [`EXIT_TIMEOUT`].
fn end(pid: u32) -> io::Result<()> {
    // Opened first: the system gives no other process this number while the handle is held.
    // SAFETY: opening a process has no preconditions.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
    if process.is_null() {
        let error = io::Error::last_os_error();
        // It ended since it answered.
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(());
        }
        return Err(io::Error::new(
            error.kind(),
            format!(
                "cannot stop the host (process {pid}): {error}. If it runs as administrator, run this command as administrator."
            ),
        ));
    }
    // SAFETY: the call returned a handle that nothing else owns.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let name = install::stop_event(pid);
    // SAFETY: the name ends in NUL.
    let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
    if event.is_null() {
        let error = io::Error::last_os_error();
        if ended(&process, Duration::ZERO)? {
            return Ok(());
        }
        return Err(io::Error::new(
            error.kind(),
            format!(
                "cannot reach the host (process {pid}): {error}. End nestletd.exe in Task Manager."
            ),
        ));
    }
    // SAFETY: the call returned a handle that nothing else owns.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    // SAFETY: the handle is open for this.
    check(unsafe { SetEvent(event.as_raw_handle()) })?;
    if ended(&process, EXIT_TIMEOUT)? {
        return Ok(());
    }
    eprintln!(
        "the host did not stop in {} seconds: ending it",
        EXIT_TIMEOUT.as_secs()
    );
    // SAFETY: the handle is open for this.
    check(unsafe { TerminateProcess(process.as_raw_handle(), 1) })?;
    if ended(&process, CONNECT_TIMEOUT)? {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "the host (process {pid}) does not end: restart Windows"
    )))
}

/// The key that holds the sign-in entry.
fn run_key() -> Vec<u16> {
    // The tests leave the entry of this user alone.
    #[cfg(debug_assertions)]
    if let Some(key) = env::var_os("NESTLET_TEST_RUN_KEY") {
        return wide(&key);
    }
    wide(RUN_KEY.as_ref())
}

/// The command Windows runs at sign-in, if the host is installed.
fn signin_entry() -> io::Result<Option<String>> {
    let (key, value) = (run_key(), wide(RUN_VALUE.as_ref()));
    let mut text = [0_u16; 1024];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: the names end in NUL and `text` has `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match status {
        0 => {
            // The size counts the NUL at the end.
            let length = (size as usize / 2).saturating_sub(1);
            Ok(Some(String::from_utf16_lossy(&text[..length])))
        }
        ERROR_FILE_NOT_FOUND => Ok(None),
        status => Err(registry("read", status)),
    }
}

/// The program Windows starts at sign-in, or none when no host was set up.
pub(super) fn program() -> io::Result<Option<PathBuf>> {
    Ok(signin_entry()?.map(|command| command.trim_matches('"').into()))
}

fn set_signin_entry(command: &str) -> io::Result<()> {
    let (key, value) = (run_key(), wide(RUN_VALUE.as_ref()));
    let text = wide(command.as_ref());
    // SAFETY: the names end in NUL, and `text` has the bytes given.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            text.as_ptr().cast(),
            size_of_val(&*text) as u32,
        )
    };
    match status {
        0 => Ok(()),
        status => Err(registry("write", status)),
    }
}

fn registry(what: &str, status: u32) -> io::Error {
    let error = io::Error::from_raw_os_error(status as i32);
    io::Error::new(
        error.kind(),
        format!(r"cannot {what} the sign-in entry HKCU\{RUN_KEY}\{RUN_VALUE}: {error}"),
    )
}

/// Print the end of the host's log, and with `follow` what is added until Ctrl-C.
fn logs(follow: bool) -> io::Result<()> {
    let path = log_file()?;
    let mut log = File::open(&path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot read the host's log {}: {error}", path.display()),
        )
    })?;
    let mut out = io::stdout().lock();
    let mut bytes = Vec::new();
    log.read_to_end(&mut bytes)?;
    out.write_all(String::from_utf8_lossy(tail(&bytes)).as_bytes())?;
    out.flush()?;
    if !follow {
        return Ok(());
    }
    loop {
        // A start that found the log too long renamed it and began another. Looked at before the
        // old one is read to its end, so that nothing of it is missed.
        let renamed =
            sys::path_id(&path).is_ok_and(|new| sys::file_id(&log).is_ok_and(|old| old != new));
        bytes.clear();
        log.read_to_end(&mut bytes)?;
        out.write_all(String::from_utf8_lossy(&bytes).as_bytes())?;
        out.flush()?;
        match File::open(&path) {
            Ok(new) if renamed => log = new,
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// The last [`LOG_LINES`] lines of `log`.
fn tail(log: &[u8]) -> &[u8] {
    let body = log.strip_suffix(b"\n").unwrap_or(log);
    let mut ends = body
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, byte)| **byte == b'\n');
    match ends.nth(LOG_LINES - 1) {
        Some((at, _)) => &log[at + 1..],
        None => log,
    }
}

/// `text` with the NUL Windows wants at its end.
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_log_is_its_last_lines_whole() {
        let log: String = (0..LOG_LINES + 5).map(|line| format!("{line}\n")).collect();
        let shown = std::str::from_utf8(tail(log.as_bytes())).unwrap();
        assert_eq!(shown.lines().count(), LOG_LINES);
        assert!(shown.starts_with("5\n"), "{shown}");
        assert!(
            shown.ends_with(&format!("\n{}\n", LOG_LINES + 4)),
            "{shown}"
        );
        assert_eq!(tail(b"one\ntwo"), b"one\ntwo");
        assert_eq!(tail(b""), b"");
    }
}
