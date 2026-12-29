//! Linux child processes tracked by atomic pidfds.
use std::{
    ffi::{CString, OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{ffi::OsStrExt, process::ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{ExitStatus, Output},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

// Reap both a clone child that failed before exec and an ordinary child after exec.
const WALL: libc::c_int = 0x40000000;
const CLOSE_RANGE_CLOEXEC: libc::c_uint = 4;

#[repr(C)]
#[derive(Default)]
struct CloneArgs {
    flags: u64,
    pidfd: u64,
    child_tid: u64,
    parent_tid: u64,
    exit_signal: u64,
    stack: u64,
    stack_size: u64,
    tls: u64,
    set_tid: u64,
    set_tid_size: u64,
    cgroup: u64,
}

use super::ProcessRedirect as Redirect;

pub struct Command {
    pub program: OsString,
    executable: Option<OwnedFd>,
    pub arguments: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
    pub cwd: Option<OsString>,
    verified_cwd: Option<(OsString, OwnedFd)>,
    private_network: bool,
    inherit_owner_root: bool,
    pub stdin: Redirect,
    pub stdout: Redirect,
    pub stderr: Redirect,
    pub inherit: Vec<RawFd>,
    /// Duplicate one descriptor to a fixed number in the child only.
    /// The caller must keep the source open until `spawn` returns.
    pub map_fd: Option<(RawFd, RawFd)>,
}

impl Command {
    pub fn from_std(command: &std::process::Command) -> Self {
        let mut environment: std::collections::BTreeMap<OsString, OsString> =
            std::env::vars_os().collect();
        for (key, value) in command.get_envs() {
            match value {
                Some(value) => {
                    environment.insert(key.to_owned(), value.to_owned());
                }
                None => {
                    environment.remove(key);
                }
            }
        }
        Self {
            program: command.get_program().to_owned(),
            executable: None,
            arguments: command.get_args().map(OsStr::to_owned).collect(),
            environment: environment.into_iter().collect(),
            cwd: command
                .get_current_dir()
                .map(|path| path.as_os_str().to_owned()),
            verified_cwd: None,
            private_network: false,
            inherit_owner_root: true,
            stdin: Redirect::Null,
            stdout: Redirect::Null,
            stderr: Redirect::Null,
            inherit: Vec::new(),
            map_fd: None,
        }
    }
}

impl Command {
    /// Resolve an external directory inside the child's mount namespace and verify its identity.
    pub fn set_verified_cwd(&mut self, path: &Path, pinned: OwnedFd) {
        self.cwd = None;
        self.verified_cwd = Some((path.as_os_str().to_owned(), pinned));
    }

    /// Keep a child's network and inherited descriptors separate from other runtime processes.
    pub fn isolate_share(&mut self) {
        self.private_network = true;
        self.inherit_owner_root = false;
    }
}

impl Command {
    /// Execute an already-open native executable without reopening a filesystem path.
    /// The descriptor stays owned until spawn completes; scripts are not supported.
    pub fn from_executable(executable: OwnedFd, name: &OsStr) -> Self {
        let mut command = Self::new(Path::new(name));
        command.executable = Some(executable);
        command
    }

    pub(crate) fn set_executable(&mut self, executable: OwnedFd) {
        self.executable = Some(executable);
    }
}

impl Command {
    pub fn new(program: &Path) -> Self {
        Self {
            program: program.as_os_str().to_owned(),
            executable: None,
            arguments: Vec::new(),
            environment: std::env::vars_os().collect(),
            cwd: None,
            verified_cwd: None,
            private_network: false,
            inherit_owner_root: true,
            stdin: Redirect::Null,
            stdout: Redirect::Null,
            stderr: Redirect::Null,
            inherit: Vec::new(),
            map_fd: None,
        }
    }
}

#[derive(Debug, Default)]
struct State {
    closing: bool,
    children: Vec<Arc<ChildState>>,
}

#[derive(Debug)]
struct ChildState {
    pidfd: OwnedFd,
    result: Mutex<Option<Result<ExitStatus, (io::ErrorKind, String)>>>,
}

impl ChildState {
    fn try_reap(&self) -> io::Result<Option<ExitStatus>> {
        let mut result = self.result.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(result) = &*result {
            return result
                .as_ref()
                .map(|status| Some(*status))
                .map_err(|(kind, message)| io::Error::new(*kind, message.clone()));
        }
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        loop {
            let rc = unsafe {
                libc::waitid(
                    libc::P_PIDFD,
                    self.pidfd.as_raw_fd() as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | WALL,
                )
            };
            if rc == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            let error = if error.raw_os_error() == Some(libc::ECHILD) {
                io::Error::other("embedded child exit status was reaped outside its runtime")
            } else {
                error
            };
            *result = Some(Err((error.kind(), error.to_string())));
            return Err(error);
        }
        if unsafe { info.si_pid() } == 0 {
            return Ok(None);
        }
        let code = unsafe { info.si_status() };
        let raw = match info.si_code {
            libc::CLD_EXITED => code << 8,
            libc::CLD_KILLED => code,
            libc::CLD_DUMPED => code | 0x80,
            _ => {
                let error = io::Error::other("unexpected embedded child status");
                *result = Some(Err((error.kind(), error.to_string())));
                return Err(error);
            }
        };
        let status = ExitStatus::from_raw(raw);
        *result = Some(Ok(status));
        Ok(Some(status))
    }

    fn wait_ready(&self, deadline: Option<Instant>) -> io::Result<()> {
        loop {
            let timeout = match deadline {
                Some(deadline) => {
                    let remaining =
                        deadline
                            .checked_duration_since(Instant::now())
                            .ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "child cleanup was not confirmed",
                                )
                            })?;
                    (remaining.as_millis() + 1).min(i32::MAX as u128) as i32
                }
                None => -1,
            };
            let mut fd = libc::pollfd {
                fd: self.pidfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut fd, 1, timeout) };
            if rc > 0 {
                return Ok(());
            }
            if rc == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "child cleanup was not confirmed",
                ));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

type Job = (Command, Arc<Mutex<State>>, mpsc::Sender<io::Result<Child>>);

/// Owns every process started through this runtime, without changing application signal handlers.
pub(crate) struct CreatedStorageFile {
    pub(crate) file: File,
    parent: OwnedFd,
    name: CString,
    committed: bool,
}

impl CreatedStorageFile {
    pub(crate) fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for CreatedStorageFile {
    fn drop(&mut self) {
        if !self.committed {
            unsafe { libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), 0) };
        }
    }
}

pub struct Owner {
    state: Arc<Mutex<State>>,
    sender: mpsc::Sender<Job>,
    mapped: Option<(OwnedFd, RawFd)>,
    executables: Mutex<Executables>,
    root: Arc<dyn std::any::Any + Send + Sync>,
}

enum Executables {
    Unconfigured { used: bool },
    Sealed(std::collections::BTreeMap<OsString, (OwnedFd, bool)>),
}

fn file_identity(file: &OwnedFd) -> io::Result<(libc::dev_t, libc::ino_t)> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    Ok((stat.st_dev, stat.st_ino))
}

impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessOwner").finish_non_exhaustive()
    }
}

impl Owner {
    pub fn new(root: Arc<dyn std::any::Any + Send + Sync>) -> io::Result<Self> {
        Self::start(root, None)
    }

    /// Give every owned child a descriptor at a fixed child-local number.
    pub fn with_descriptor(
        root: Arc<dyn std::any::Any + Send + Sync>,
        source: RawFd,
        target: RawFd,
    ) -> io::Result<Self> {
        if target < 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid mapped descriptor",
            ));
        }
        Self::start(root, Some((dup(source)?, target)))
    }

    fn start(
        root: Arc<dyn std::any::Any + Send + Sync>,
        mapped: Option<(OwnedFd, RawFd)>,
    ) -> io::Result<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let (sender, jobs) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("nestlet-embedded-spawner".into())
            .spawn(move || {
                for (command, state, reply) in jobs {
                    let result = spawn(command, &state);
                    let _ = reply.send(result);
                }
            })?;
        Ok(Self {
            state,
            sender,
            mapped,
            executables: Mutex::new(Executables::Unconfigured { used: false }),
            root,
        })
    }

    pub fn root<T: std::any::Any + Send + Sync>(&self) -> Option<Arc<T>> {
        self.root.clone().downcast::<T>().ok()
    }

    /// Descriptor number reserved for this owner's storage in each child.
    pub fn mapped_target(&self) -> Option<RawFd> {
        self.mapped_descriptor().map(|(_, target)| target)
    }

    pub(crate) fn mapped_descriptor(&self) -> Option<(RawFd, RawFd)> {
        self.mapped
            .as_ref()
            .map(|(source, target)| (source.as_raw_fd(), *target))
    }

    fn storage_relative(&self, path: &Path) -> io::Result<(RawFd, PathBuf)> {
        use std::os::unix::fs::MetadataExt;

        let (source, target) = self.mapped_descriptor().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "owner has no storage descriptor",
            )
        })?;
        let child_root = PathBuf::from(format!("/proc/self/fd/{target}"));
        let relative = if let Ok(relative) = path.strip_prefix(&child_root) {
            relative.to_owned()
        } else {
            let proc_fds = PathBuf::from(format!("/proc/{}/fd", std::process::id()));
            let remainder = path.strip_prefix(&proc_fds).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "path is outside storage")
            })?;
            let mut components = remainder.components();
            let fd = match components.next() {
                Some(std::path::Component::Normal(fd))
                    if fd.as_bytes().iter().all(u8::is_ascii_digit) && !fd.is_empty() =>
                {
                    fd
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid storage descriptor",
                    ));
                }
            };
            let expected = File::open(proc_fds.join(source.to_string()))?.metadata()?;
            let actual = File::open(proc_fds.join(fd))?.metadata()?;
            if (expected.dev(), expected.ino()) != (actual.dev(), actual.ino()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "path belongs to another storage",
                ));
            }
            components.as_path().to_owned()
        };
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid storage path",
            ));
        }
        Ok((source, relative))
    }

    pub(crate) fn storage_child_path(&self, path: &Path) -> io::Result<PathBuf> {
        let (_, relative) = self.storage_relative(path)?;
        let (_, target) = self
            .mapped_descriptor()
            .expect("storage_relative checked mapping");
        Ok(PathBuf::from(format!("/proc/self/fd/{target}")).join(relative))
    }

    pub(crate) fn open_storage_file(&self, path: &Path) -> io::Result<File> {
        self.open_storage_file_mode(path, libc::O_RDWR)
    }

    pub(crate) fn open_storage_file_mode(
        &self,
        path: &Path,
        mode: libc::c_int,
    ) -> io::Result<File> {
        let (source, relative) = self.storage_relative(path)?;
        let name = CString::new(relative.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "storage path contains NUL")
        })?;
        #[repr(C)]
        struct OpenHow {
            flags: u64,
            mode: u64,
            resolve: u64,
        }
        let how = OpenHow {
            flags: (mode | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK) as u64,
            mode: 0,
            resolve: 0x02 | 0x04 | 0x08,
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                source,
                name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(fd as RawFd) };
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "storage file is not regular",
            ));
        }
        Ok(file)
    }

    pub(crate) fn create_storage_file(&self, path: &Path) -> io::Result<CreatedStorageFile> {
        let (source, relative) = self.storage_relative(path)?;
        let parent = relative.parent().unwrap_or_else(|| Path::new(""));
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let parent_name = CString::new(parent.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "storage path contains NUL")
        })?;
        let name = CString::new(relative.file_name().unwrap().as_bytes()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "storage path contains NUL")
        })?;
        #[repr(C)]
        struct OpenHow {
            flags: u64,
            mode: u64,
            resolve: u64,
        }
        let how = OpenHow {
            flags: (libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
            mode: 0,
            resolve: 0x02 | 0x04 | 0x08,
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                source,
                parent_name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let parent = unsafe { OwnedFd::from_raw_fd(fd as RawFd) };
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(CreatedStorageFile {
            file: unsafe { File::from_raw_fd(fd) },
            parent,
            name,
            committed: false,
        })
    }

    /// Install a complete sealed engine before this owner starts its first child.
    /// Only assets marked executable may be used as programs.
    pub fn install_engine(&self, files: Vec<(OsString, OwnedFd, bool)>) -> io::Result<()> {
        let mut sealed = std::collections::BTreeMap::new();
        let required =
            libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
        for (name, file, executable) in files {
            let seals = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) };
            if name.is_empty() || seals < 0 || seals & required != required {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid sealed executable",
                ));
            }
            if sealed.insert(name, (file, executable)).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "duplicate executable name",
                ));
            }
        }
        if !sealed.values().any(|(_, executable)| *executable) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no executable assets",
            ));
        }
        let mut current = self.executables.lock().unwrap_or_else(|e| e.into_inner());
        match &*current {
            Executables::Unconfigured { used: false } => *current = Executables::Sealed(sealed),
            _ => {
                return Err(io::Error::other(
                    "process owner has already been used or configured",
                ));
            }
        }
        Ok(())
    }

    /// Duplicate one sealed engine asset without reopening its pathname.
    pub fn engine_asset(&self, name: &Path) -> io::Result<File> {
        let executables = self.executables.lock().unwrap_or_else(|e| e.into_inner());
        match &*executables {
            Executables::Sealed(files) => files
                .get(name.as_os_str())
                .map(|(file, _)| file.try_clone().map(File::from))
                .transpose()?
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "engine asset is missing")),
            Executables::Unconfigured { .. } => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "verified engine is not installed",
            )),
        }
    }

    pub fn spawn(self: &Arc<Self>, mut command: Command) -> io::Result<Child> {
        {
            let mut executables = self.executables.lock().unwrap_or_else(|e| e.into_inner());
            match &mut *executables {
                Executables::Unconfigured { used } => *used = true,
                Executables::Sealed(files) => {
                    let (executable, _) = files
                        .get(&command.program)
                        .filter(|(_, executable)| *executable)
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "executable is not in the verified engine",
                            )
                        })?;
                    if let Some(requested) = &command.executable
                        && file_identity(requested)? != file_identity(executable)?
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "executable differs from the verified engine",
                        ));
                    }
                    command.executable = Some(executable.try_clone()?);
                }
            }
        }
        if let Some((source, target)) = &self.mapped
            && command.inherit_owner_root
        {
            if command.map_fd.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the owner already maps a descriptor",
                ));
            }
            command.map_fd = Some((source.as_raw_fd(), *target));
        }
        let (reply, result) = mpsc::channel();
        self.sender
            .send((command, self.state.clone(), reply))
            .map_err(|_| io::Error::other("embedded spawner stopped"))?;
        let mut child = result
            .recv()
            .map_err(|_| io::Error::other("embedded spawner stopped"))??;
        child._owner = Some(self.clone());
        Ok(child)
    }

    pub fn is_closing(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closing
    }

    /// Close admission before signalling. The caller must still wait for each operation to reap.
    pub fn kill(&self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closing = true;
        let mut error = None;
        for child in &state.children {
            let result = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    child.pidfd.as_raw_fd(),
                    libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(),
                    0u32,
                )
            };
            if result < 0 {
                let current = io::Error::last_os_error();
                if current.raw_os_error() != Some(libc::ESRCH) && error.is_none() {
                    error = Some(current);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }

    /// Close admission and wait at most `timeout` for every registered child to be reaped.
    /// Call `kill` first when running children must be terminated.
    pub fn wait_all(&self, timeout: Duration) -> io::Result<()> {
        let children = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closing = true;
            state.children.clone()
        };
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "child cleanup timeout is too large",
            )
        })?;
        let mut failure = None;
        for child in children {
            loop {
                match child.try_reap() {
                    Ok(Some(_)) => break,
                    Ok(None) => {}
                    Err(error) => {
                        failure.get_or_insert(error);
                        break;
                    }
                }
                if let Err(error) = child.wait_ready(Some(deadline)) {
                    failure.get_or_insert(error);
                    break;
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

pub struct Child {
    _owner: Option<Arc<Owner>>,
    pid: u32,
    state: Arc<ChildState>,
    detached: bool,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
}

impl std::fmt::Debug for Child {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Child")
            .field("pid", &self.pid)
            .field("state", &self.state)
            .finish()
    }
}

impl Child {
    pub(crate) fn defer_reap(&mut self) -> io::Result<()> {
        self.defer_reap_with(|state| {
            thread::Builder::new()
                .name("nestlet-child-reaper".into())
                .spawn(move || {
                    if state.wait_ready(None).is_ok() {
                        let _ = state.try_reap();
                    }
                })
                .map(drop)
        })
    }

    fn defer_reap_with(
        &mut self,
        spawn: impl FnOnce(Arc<ChildState>) -> io::Result<()>,
    ) -> io::Result<()> {
        self.detached = true;
        spawn(self.state.clone()).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("child could not be collected and may remain a zombie: {error}"),
            )
        })
    }

    pub fn id(&self) -> u32 {
        self.pid
    }
    pub fn terminate(&mut self) -> io::Result<()> {
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.state.pidfd.as_raw_fd(),
                libc::SIGTERM,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn kill(&mut self) -> io::Result<()> {
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.state.pidfd.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.state.try_reap()
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.state.try_reap()? {
                return Ok(status);
            }
            self.state.wait_ready(None)?;
        }
    }

    pub(super) fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.state.try_reap()? {
            return Ok(Some(status));
        }
        // A timeout too large to add to the clock waits without a deadline. `wait_ready`
        // retries EINTR and reports a passed deadline as `TimedOut`.
        match self.state.wait_ready(Instant::now().checked_add(timeout)) {
            Err(error) if error.kind() != io::ErrorKind::TimedOut => Err(error),
            _ => self.state.try_reap(),
        }
    }

    pub fn wait_with_output(mut self) -> io::Result<Output> {
        let stdout = self.stdout.take().map(|mut file| {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).map(|_| bytes)
            })
        });
        let stderr = self.stderr.take().map(|mut file| {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).map(|_| bytes)
            })
        });
        let status = self.wait()?;
        let collect = |reader: Option<thread::JoinHandle<io::Result<Vec<u8>>>>| match reader {
            Some(reader) => reader
                .join()
                .map_err(|_| io::Error::other("child output reader panicked"))?,
            None => Ok(Vec::new()),
        };
        Ok(Output {
            status,
            stdout: collect(stdout)?,
            stderr: collect(stderr)?,
        })
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if !self.detached && !matches!(self.state.try_reap(), Ok(Some(_))) {
            let _ = self.kill();
            let _ = self.defer_reap();
        }
    }
}

fn cstring(value: &OsStr) -> io::Result<CString> {
    CString::new(value.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "process argument contains NUL"))
}

fn dup(fd: RawFd) -> io::Result<OwnedFd> {
    let fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let first = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let second = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    Ok((dup(first.as_raw_fd())?, dup(second.as_raw_fd())?))
}

#[cfg(test)]
unsafe fn test_pause(hook: Option<(RawFd, u8)>, phase: u8) {
    if let Some((fd, requested)) = hook
        && (requested == phase || (requested == b'T' && phase == b'B'))
    {
        let message = [phase, 0, 0, 0, 0];
        unsafe {
            libc::send(
                fd,
                message.as_ptr().cast(),
                message.len(),
                libc::MSG_NOSIGNAL,
            );
            let mut release = [0u8];
            libc::recv(fd, release.as_mut_ptr().cast(), 1, 0);
        }
    }
}

fn write_mapping(directory: RawFd, name: &std::ffi::CStr, value: &str) -> io::Result<()> {
    let fd = unsafe {
        libc::openat(
            directory,
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    file.write_all(value.as_bytes())
}

fn redirect(spec: Redirect, input: bool) -> io::Result<(OwnedFd, Option<File>)> {
    match spec {
        Redirect::Null => {
            let fd = unsafe {
                libc::open(
                    c"/dev/null".as_ptr(),
                    (if input {
                        libc::O_RDONLY
                    } else {
                        libc::O_WRONLY
                    }) | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            Ok((dup(fd.as_raw_fd())?, None))
        }
        Redirect::Fd(fd) => Ok((dup(fd.as_raw_fd())?, None)),
        Redirect::Pipe if !input => {
            let (read, write) = pipe()?;
            Ok((write, Some(File::from(read))))
        }
        Redirect::Pipe => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "piped stdin is not supported",
        )),
    }
}

fn spawn(command: Command, shared: &Arc<Mutex<State>>) -> io::Result<Child> {
    let executable = match command.executable.as_ref() {
        Some(file)
            if command
                .map_fd
                .is_some_and(|(_, target)| file.as_raw_fd() == target) =>
        {
            Some(dup(file.as_raw_fd())?)
        }
        _ => None,
    };
    let executable_fd = executable
        .as_ref()
        .or(command.executable.as_ref())
        .map(AsRawFd::as_raw_fd);
    let program = cstring(&command.program)?;
    let mut args = vec![program.clone()];
    for arg in &command.arguments {
        args.push(cstring(arg)?);
    }
    let mut argv: Vec<_> = args.iter().map(|s| s.as_ptr()).collect();
    argv.push(std::ptr::null());
    let env: Vec<CString> = command
        .environment
        .iter()
        .map(|(key, value)| {
            let mut bytes = key.as_os_str().as_bytes().to_vec();
            if bytes.is_empty() || bytes.contains(&b'=') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid environment name",
                ));
            }
            bytes.push(b'=');
            bytes.extend_from_slice(value.as_os_str().as_bytes());
            CString::new(bytes).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "environment contains NUL")
            })
        })
        .collect::<io::Result<_>>()?;
    let mut envp: Vec<_> = env.iter().map(|s| s.as_ptr()).collect();
    envp.push(std::ptr::null());
    let cwd = command.cwd.as_deref().map(cstring).transpose()?;
    let verified_cwd = command
        .verified_cwd
        .as_ref()
        .map(|(path, fd)| cstring(path).map(|path| (path, fd.as_raw_fd())))
        .transpose()?;
    let mapped = command
        .map_fd
        .map(|(source, target)| {
            if target < 3
                || command
                    .inherit
                    .iter()
                    .any(|&fd| fd == target && fd != source)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "mapped descriptor collides with another inherited descriptor",
                ));
            }
            let duplicate = dup(source)?;
            let duplicate = if duplicate.as_raw_fd() == target {
                dup(duplicate.as_raw_fd())?
            } else {
                duplicate
            };
            Ok((duplicate, target))
        })
        .transpose()?;
    let (stdin, _) = redirect(command.stdin, true)?;
    let (stdout, out) = redirect(command.stdout, false)?;
    let (stderr, err) = redirect(command.stderr, false)?;
    let (error_read, mut error_write) = pipe()?;
    if mapped
        .as_ref()
        .is_some_and(|(_, target)| *target == error_write.as_raw_fd())
    {
        error_write = dup(error_write.as_raw_fd())?;
    }
    let (ready_read, ready_write) = pipe()?;
    let (start_read, start_write) = pipe()?;
    let uid = unsafe { libc::geteuid() };
    let gid = unsafe { libc::getegid() };
    #[cfg(test)]
    let test_hook = std::env::var("NESTLET_OWNER_HANDSHAKE_HOOK")
        .ok()
        .and_then(|value| {
            let (fd, phase) = value.split_once(':')?;
            Some((
                fd.parse::<RawFd>().ok()?,
                phase.as_bytes().first().copied()?,
            ))
        });
    // PDEATHSIG follows the creating thread, not its thread group.  A process
    // pidfd would miss that thread exiting between clone3 and prctl.
    let parent = unsafe { libc::syscall(libc::SYS_gettid) as libc::pid_t };
    let parent_pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, parent, libc::O_EXCL) as i32 };
    if parent_pidfd < 0 {
        let error = io::Error::last_os_error();
        return Err(io::Error::new(
            error.kind(),
            format!("embedded child needs thread pidfd support (Linux 6.9+): {error}"),
        ));
    }
    let parent_pidfd = unsafe { OwnedFd::from_raw_fd(parent_pidfd) };
    let mut pidfd = -1i32;
    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
    if state.closing {
        return Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "embedded runtime is closing",
        ));
    }
    // Keep uncollected children and failures; successfully reaped entries need no registry.
    state.children.retain(|child| {
        !matches!(
            *child.result.lock().unwrap_or_else(|e| e.into_inner()),
            Some(Ok(_))
        )
    });
    let args = CloneArgs {
        flags: (libc::CLONE_PIDFD
            | libc::CLONE_NEWUSER
            | libc::CLONE_NEWPID
            | libc::CLONE_NEWNS
            | if command.private_network {
                libc::CLONE_NEWNET
            } else {
                0
            }) as u64,
        pidfd: (&mut pidfd as *mut i32) as u64,
        ..CloneArgs::default()
    };
    let pid = unsafe { libc::syscall(libc::SYS_clone3, &args, std::mem::size_of::<CloneArgs>()) };
    if pid < 0 {
        let error = io::Error::last_os_error();
        return Err(io::Error::new(
            error.kind(),
            format!("embedded child needs clone3, pidfd, user, PID and mount namespaces: {error}"),
        ));
    }
    if pid == 0 {
        unsafe {
            libc::close(ready_read.as_raw_fd());
            libc::close(start_write.as_raw_fd());
            #[cfg(test)]
            test_pause(test_hook, b'B');
            let mut failed = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0;
            #[cfg(test)]
            test_pause(test_hook, b'A');
            let mut parent_watch = libc::pollfd {
                fd: parent_pidfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if !failed {
                loop {
                    let ready = libc::poll(&mut parent_watch, 1, 0);
                    if ready < 0 && *libc::__errno_location() == libc::EINTR {
                        continue;
                    }
                    if ready != 0 {
                        if ready > 0 {
                            *libc::__errno_location() = libc::ECHILD;
                        }
                        failed = true;
                    }
                    break;
                }
            }
            let byte = [1u8];
            if !failed && libc::write(ready_write.as_raw_fd(), byte.as_ptr().cast(), 1) != 1 {
                failed = true;
            }
            if !failed {
                let mut watch = [
                    libc::pollfd {
                        fd: parent_pidfd.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: start_read.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                loop {
                    let result = libc::poll(watch.as_mut_ptr(), 2, -1);
                    if result < 0 && *libc::__errno_location() == libc::EINTR {
                        continue;
                    }
                    if result < 0 {
                        failed = true;
                    } else if watch[0].revents != 0 {
                        *libc::__errno_location() = libc::ECHILD;
                        failed = true;
                    } else {
                        let mut start = [0u8];
                        if libc::read(start_read.as_raw_fd(), start.as_mut_ptr().cast(), 1) != 1
                            || start[0] != 1
                        {
                            *libc::__errno_location() = libc::ECHILD;
                            failed = true;
                        }
                    }
                    break;
                }
            }
            if !failed
                && libc::mount(
                    std::ptr::null(),
                    c"/".as_ptr(),
                    std::ptr::null(),
                    libc::MS_REC | libc::MS_PRIVATE,
                    std::ptr::null(),
                ) != 0
            {
                failed = true;
            }
            if !failed
                && libc::mount(
                    c"proc".as_ptr(),
                    c"/proc".as_ptr(),
                    c"proc".as_ptr(),
                    libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                    std::ptr::null(),
                ) != 0
            {
                failed = true;
            }
            if !failed
                && libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC) != 0
            {
                failed = true;
            }
            if !failed {
                for (from, to) in [
                    (stdin.as_raw_fd(), 0),
                    (stdout.as_raw_fd(), 1),
                    (stderr.as_raw_fd(), 2),
                ] {
                    if libc::dup2(from, to) < 0 {
                        failed = true;
                        break;
                    }
                }
            }
            if !failed {
                for &fd in &command.inherit {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        failed = true;
                        break;
                    }
                }
            }
            if !failed
                && let Some((source, target)) = &mapped
                && libc::dup2(source.as_raw_fd(), *target) < 0
            {
                failed = true;
            }
            if !failed
                && let Some(cwd) = &cwd
                && libc::chdir(cwd.as_ptr()) != 0
            {
                failed = true;
            }
            if !failed && let Some((path, pinned)) = &verified_cwd {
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
                let slash = libc::open(
                    c"/".as_ptr(),
                    libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
                );
                let fd = if slash < 0 {
                    -1
                } else {
                    libc::syscall(
                        libc::SYS_openat2,
                        slash,
                        path.as_ptr(),
                        &how,
                        std::mem::size_of::<OpenHow>(),
                    ) as i32
                };
                if slash >= 0 {
                    libc::close(slash);
                }
                if fd < 0 {
                    failed = true;
                } else {
                    let mut expected: libc::stat = std::mem::zeroed();
                    let mut actual: libc::stat = std::mem::zeroed();
                    if libc::fstat(*pinned, &mut expected) != 0 || libc::fstat(fd, &mut actual) != 0
                    {
                        failed = true;
                    } else if expected.st_dev != actual.st_dev || expected.st_ino != actual.st_ino {
                        *libc::__errno_location() = libc::ESTALE;
                        failed = true;
                    } else if libc::fchdir(fd) != 0 {
                        failed = true;
                    }
                    let error = *libc::__errno_location();
                    libc::close(fd);
                    *libc::__errno_location() = error;
                }
            }
            if !failed {
                if let Some(fd) = executable_fd {
                    libc::syscall(
                        libc::SYS_execveat,
                        fd,
                        c"".as_ptr(),
                        argv.as_ptr(),
                        envp.as_ptr(),
                        libc::AT_EMPTY_PATH,
                    );
                } else {
                    libc::execve(program.as_ptr(), argv.as_ptr(), envp.as_ptr());
                }
            }
            let error = *libc::__errno_location();
            libc::write(
                error_write.as_raw_fd(),
                (&error as *const i32).cast(),
                std::mem::size_of::<i32>(),
            );
            libc::_exit(127);
        }
    }
    let child_state = Arc::new(ChildState {
        pidfd: unsafe { OwnedFd::from_raw_fd(pidfd) },
        result: Mutex::new(None),
    });
    state.children.push(child_state.clone());
    drop(state);
    #[cfg(test)]
    if let Some((fd, phase)) = test_hook {
        let mut message = [0u8; 5];
        message[0] = b'P';
        message[1..].copy_from_slice(&(pid as i32).to_ne_bytes());
        unsafe {
            libc::send(
                fd,
                message.as_ptr().cast(),
                message.len(),
                libc::MSG_NOSIGNAL,
            );
            if phase == b'T' {
                libc::syscall(libc::SYS_exit, 0);
            }
        };
    }
    drop(error_write);
    drop(ready_write);
    drop(start_read);
    let mut child = Child {
        _owner: None,
        pid: pid as u32,
        state: child_state,
        detached: false,
        stdout: out,
        stderr: err,
    };
    let setup = (|| -> io::Result<()> {
        // Holding this proc directory pins the original PID even if another thread reaps it.
        let proc = File::open(format!("/proc/{pid}"))?;
        let mut watch = libc::pollfd {
            fd: child.state.pidfd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let present = loop {
            let present = unsafe { libc::poll(&mut watch, 1, 0) };
            if present >= 0 {
                break present;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        };
        if present != 0 {
            return Err(io::Error::other(
                "embedded child exited before namespace setup",
            ));
        }
        let mut ready = [0u8];
        File::from(ready_read).read_exact(&mut ready)?;
        if ready != [1] {
            return Err(io::Error::other(
                "embedded child did not arm parent-death protection",
            ));
        }
        write_mapping(proc.as_raw_fd(), c"uid_map", &format!("0 {uid} 1\n"))?;
        write_mapping(proc.as_raw_fd(), c"setgroups", "deny\n")?;
        write_mapping(proc.as_raw_fd(), c"gid_map", &format!("0 {gid} 1\n"))?;
        File::from(start_write).write_all(&[1])?;
        Ok(())
    })();
    if let Err(error) = setup {
        return Err(io::Error::new(
            error.kind(),
            format!("embedded child namespace setup failed: {error}"),
        ));
    }
    let mut error = [0u8; std::mem::size_of::<i32>()];
    let mut reader = File::from(error_read);
    let mut n = 0;
    while n < error.len() {
        match reader.read(&mut error[n..]) {
            Ok(0) => break,
            Ok(count) => n += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    if n != 0 {
        let _ = child.wait();
        return Err(if n == error.len() {
            io::Error::from_raw_os_error(i32::from_ne_bytes(error))
        } else {
            io::Error::other("embedded child reported an incomplete exec error")
        });
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::FileTypeExt,
        process::Command as HostCommand,
        time::{Duration, Instant},
    };

    fn sleeper(owner: &Arc<Owner>) -> io::Result<Child> {
        let mut command = Command::new(Path::new("/bin/sleep"));
        command.arguments.push("30".into());
        owner.spawn(command)
    }

    fn gone(child: &mut Child) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            match child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => return false,
            }
        }
        false
    }

    #[test]
    fn close_isolated_owner_does_not_signal_other_children() {
        let first = Arc::new(Owner::new(Arc::new(())).unwrap());
        let second = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut one = sleeper(&first).unwrap();
        let mut two = sleeper(&second).unwrap();
        let mut unrelated = HostCommand::new("/bin/sleep").arg("30").spawn().unwrap();
        let closed = first.kill();
        let waited = first.wait_all(Duration::from_secs(5));
        let one_gone = gone(&mut one);
        let other_running =
            two.try_wait().unwrap().is_none() && unrelated.try_wait().unwrap().is_none();
        let _ = second.kill();
        let _ = two.wait();
        let _ = unrelated.kill();
        let _ = unrelated.wait();
        closed.unwrap();
        waited.unwrap();
        assert!(one_gone);
        assert!(other_running);
    }

    #[test]
    fn mapped_descriptor_is_private_to_each_child_and_preserves_exec_errors() {
        let root_a = File::open("/proc").unwrap();
        let root_b = File::open("/").unwrap();
        let collision = File::open("/dev/null").unwrap();
        let target = collision.as_raw_fd();
        let first =
            Arc::new(Owner::with_descriptor(Arc::new(()), root_a.as_raw_fd(), target).unwrap());
        let second =
            Arc::new(Owner::with_descriptor(Arc::new(()), root_b.as_raw_fd(), target).unwrap());
        let expected = std::fs::read("/proc/version").unwrap();
        let mut jobs = Vec::new();
        for (owner, name) in [(first.clone(), "version"), (second.clone(), "proc/version")] {
            jobs.push(thread::spawn(move || {
                let mut command = Command::new(Path::new("/bin/cat"));
                command
                    .arguments
                    .push(format!("/proc/self/fd/{target}/{name}").into());
                command.stdout = Redirect::Pipe;
                owner.spawn(command).unwrap().wait_with_output().unwrap()
            }));
        }
        for job in jobs {
            let output = job.join().unwrap();
            assert!(output.status.success());
            assert_eq!(output.stdout, expected);
        }
        assert!(collision.metadata().unwrap().file_type().is_char_device());

        let free_target = unsafe { libc::fcntl(root_a.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
        assert!(free_target >= 3);
        unsafe { libc::close(free_target) };
        let mut same_slot = Command::new(Path::new("/bin/cat"));
        same_slot
            .arguments
            .push(format!("/proc/self/fd/{free_target}/version").into());
        same_slot.stdout = Redirect::Pipe;
        same_slot.map_fd = Some((root_a.as_raw_fd(), free_target));
        let direct = Arc::new(Owner::new(Arc::new(())).unwrap());
        let output = direct.spawn(same_slot).unwrap().wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, expected);

        let invalid = Command::new(Path::new("/definitely/not/a/program"));
        assert_eq!(
            first.spawn(invalid).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn exec_failure_and_close_are_reported() {
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let error = owner
            .spawn(Command::new(Path::new("/definitely/not/a/program")))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        owner.kill().unwrap();
        let error = owner
            .spawn(Command::new(Path::new("/bin/true")))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn sigkill_of_application_kills_its_owned_child() {
        const MARKER: &str = "NESTLET_PIDFD_PARENT_DEATH_TEST";
        const ROLE: &str = "NESTLET_PIDFD_DESCENDANT_ROLE";
        const TEST: &str = "spawner::isolated::tests::sigkill_of_application_kills_its_owned_child";
        if let Some(role) = std::env::var_os(ROLE) {
            if role == "init" {
                let mut descendant = HostCommand::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST])
                    .env(ROLE, "leaf")
                    .spawn()
                    .unwrap();
                loop {
                    assert!(descendant.try_wait().unwrap().is_none());
                    thread::sleep(Duration::from_millis(20));
                }
            }
            let marker = std::path::PathBuf::from(std::env::var_os(MARKER).unwrap());
            std::fs::write(marker.with_extension("leaf"), "ready").unwrap();
            loop {
                thread::park();
            }
        }
        if let Some(marker) = std::env::var_os(MARKER) {
            let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
            let mut command = Command::new(&std::env::current_exe().unwrap());
            command.arguments.extend(["--exact".into(), TEST.into()]);
            command.environment.push((ROLE.into(), "init".into()));
            let child = owner.spawn(command).unwrap();
            std::fs::write(marker, child.id().to_string()).unwrap();
            loop {
                thread::park();
            }
        }
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = (0u64..)
            .find_map(|suffix| {
                let path = std::env::temp_dir().join(format!(
                    "nestlet-pidfd-parent-{}-{suffix}",
                    std::process::id()
                ));
                match std::fs::create_dir(&path) {
                    Ok(()) => Some(Scratch(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                    Err(error) => panic!("cannot create test directory: {error}"),
                }
            })
            .unwrap();
        let marker = directory.0.join("child");
        struct Application(std::process::Child);
        impl Drop for Application {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut application = Application(
            HostCommand::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST])
                .env(MARKER, &marker)
                .spawn()
                .unwrap(),
        );
        let started = Instant::now();
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&marker)
                .ok()
                .and_then(|value| value.parse::<i32>().ok())
            {
                break pid;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "owned child did not start"
            );
            thread::sleep(Duration::from_millis(10));
        };
        while !marker.with_extension("leaf").exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "grandchild did not start"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let mut descendants = Vec::new();
        for task in std::fs::read_dir(format!("/proc/{pid}/task")).unwrap() {
            let children = std::fs::read_to_string(task.unwrap().path().join("children")).unwrap();
            descendants.extend(
                children
                    .split_whitespace()
                    .map(|value| value.parse::<i32>().unwrap()),
            );
        }
        assert_eq!(descendants.len(), 1, "expected the real grandchild");
        let mut fds = Vec::new();
        for process in [pid, descendants[0]] {
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, process, 0) as i32 };
            assert!(fd >= 0, "cannot open pidfd: {}", io::Error::last_os_error());
            fds.push(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        application.0.kill().unwrap();
        application.0.wait().unwrap();
        for fd in fds {
            let mut poll = libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            assert_eq!(
                unsafe { libc::poll(&mut poll, 1, 5000) },
                1,
                "owned process survived SIGKILL of the application"
            );
            assert_ne!(poll.revents & libc::POLLIN, 0);
        }
    }

    #[test]
    fn parent_death_during_namespace_handshake() {
        use std::os::unix::net::UnixDatagram;

        const CHILD: &str = "NESTLET_OWNER_HANDSHAKE_APPLICATION";
        const HOOK: &str = "NESTLET_OWNER_HANDSHAKE_HOOK";
        const TEST: &str = "spawner::isolated::tests::parent_death_during_namespace_handshake";
        if std::env::var_os(CHILD).is_some() {
            let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
            let _child = sleeper(&owner).unwrap();
            loop {
                thread::park();
            }
        }

        struct Application {
            process: std::process::Child,
            control: UnixDatagram,
            child: Option<OwnedFd>,
        }
        impl Drop for Application {
            fn drop(&mut self) {
                let _ = self.process.kill();
                let _ = self.control.send(&[1]);
                if let Some(child) = &self.child {
                    unsafe {
                        libc::syscall(
                            libc::SYS_pidfd_send_signal,
                            child.as_raw_fd(),
                            libc::SIGKILL,
                            std::ptr::null::<libc::siginfo_t>(),
                            0,
                        );
                    }
                }
                let _ = self.process.wait();
            }
        }

        for phase in *b"BAT" {
            let (control, sdk) = UnixDatagram::pair().unwrap();
            control
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let flags = unsafe { libc::fcntl(sdk.as_raw_fd(), libc::F_GETFD) };
            assert!(flags >= 0);
            assert_eq!(
                unsafe { libc::fcntl(sdk.as_raw_fd(), libc::F_SETFD, flags & !libc::FD_CLOEXEC) },
                0
            );
            let process = HostCommand::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST])
                .env(CHILD, "1")
                .env(HOOK, format!("{}:{}", sdk.as_raw_fd(), phase as char))
                .spawn()
                .unwrap();
            drop(sdk);
            let mut application = Application {
                process,
                control,
                child: None,
            };
            let mut stopped = false;
            while !stopped || application.child.is_none() {
                let mut message = [0u8; 5];
                assert_eq!(
                    application.control.recv(&mut message).unwrap(),
                    message.len()
                );
                match message[0] {
                    b'P' => {
                        let pid = i32::from_ne_bytes(message[1..].try_into().unwrap());
                        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) as i32 };
                        assert!(
                            fd >= 0,
                            "cannot open child pidfd: {}",
                            io::Error::last_os_error()
                        );
                        application.child = Some(unsafe { OwnedFd::from_raw_fd(fd) });
                    }
                    point if point == phase || (phase == b'T' && point == b'B') => stopped = true,
                    _ => panic!("unexpected handshake event"),
                }
            }
            if phase != b'T' {
                application.process.kill().unwrap();
                application.process.wait().unwrap();
            }
            // The pre-prctl child was paused rather than scheduled; release it
            // only after its creator has died to exercise the missed-signal race.
            if phase != b'A' {
                application.control.send(&[1]).unwrap();
            }
            let mut poll = libc::pollfd {
                fd: application.child.as_ref().unwrap().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            assert_eq!(
                unsafe { libc::poll(&mut poll, 1, 5000) },
                1,
                "child survived creator death at handshake phase {}",
                phase as char
            );
            assert_ne!(poll.revents & libc::POLLIN, 0);
            if phase == b'T' {
                assert!(
                    application.process.try_wait().unwrap().is_none(),
                    "application must remain alive when only its spawner thread exits"
                );
            }
        }
    }

    // The Rust test harness runs tests on a different thread from the initial
    // task. PDEATHSIG is per-thread, so probe it before the harness starts.
    #[used]
    #[unsafe(link_section = ".init_array")]
    static CREDENTIAL_PROBE: extern "C" fn() = credential_probe;

    extern "C" fn credential_probe() {
        unsafe {
            if libc::getenv(c"NESTLET_NAMESPACE_CREDENTIAL_TEST".as_ptr()).is_null() {
                return;
            }
            if libc::getpid() != 1 || libc::geteuid() != 0 || libc::getegid() != 0 {
                libc::_exit(11);
            }
            let mut proc_self = [0u8; 32];
            if libc::readlink(
                c"/proc/self".as_ptr(),
                proc_self.as_mut_ptr().cast(),
                proc_self.len(),
            ) != 1
                || proc_self[0] != b'1'
            {
                libc::_exit(17);
            }
            let mut signal = 0;
            if libc::prctl(libc::PR_GET_PDEATHSIG, &mut signal) != 0 || signal != libc::SIGKILL {
                libc::_exit(12);
            }
            if libc::setresuid(0, 0, 0) != 0 || libc::setresgid(0, 0, 0) != 0 {
                libc::_exit(13);
            }
            if libc::setresuid(1, 1, 1) != -1 || libc::setresgid(1, 1, 1) != -1 {
                libc::_exit(14);
            }
            #[repr(C)]
            struct CapHeader {
                version: u32,
                pid: i32,
            }
            #[repr(C)]
            struct CapData {
                effective: u32,
                permitted: u32,
                inheritable: u32,
            }
            let mut header = CapHeader {
                version: 0x2008_0522,
                pid: 0,
            };
            let caps = [
                CapData {
                    effective: 0,
                    permitted: 0,
                    inheritable: 0,
                },
                CapData {
                    effective: 0,
                    permitted: 0,
                    inheritable: 0,
                },
            ];
            if libc::syscall(libc::SYS_capset, &mut header, &caps) != 0 {
                libc::_exit(15);
            }
            if libc::prctl(libc::PR_GET_PDEATHSIG, &mut signal) != 0 || signal != libc::SIGKILL {
                libc::_exit(16);
            }
            libc::_exit(0);
        }
    }

    #[test]
    fn namespace_credentials_cannot_escape_and_death_signal_survives_capability_drop() {
        const CHILD: &str = "NESTLET_NAMESPACE_CREDENTIAL_TEST";
        use std::os::unix::fs::MetadataExt;
        let proc_before = std::fs::metadata("/proc").unwrap().dev();
        let self_before = std::fs::read_link("/proc/self").unwrap();
        assert_eq!(
            self_before,
            std::path::PathBuf::from(std::process::id().to_string())
        );
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut command = Command::new(&std::env::current_exe().unwrap());
        command.arguments.extend([
            "--exact".into(),
            "spawner::isolated::tests::namespace_credentials_cannot_escape_and_death_signal_survives_capability_drop".into(),
        ]);
        command.environment.push((CHILD.into(), "1".into()));
        let mut child = owner.spawn(command).unwrap();
        let status = child.wait().unwrap();
        assert!(status.success(), "credential probe failed: {status}");
        owner.wait_all(Duration::from_secs(5)).unwrap();
        assert_eq!(std::fs::metadata("/proc").unwrap().dev(), proc_before);
        assert_eq!(std::fs::read_link("/proc/self").unwrap(), self_before);
    }

    #[test]
    fn wait_all_shares_reaped_status_with_child() {
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut child = owner.spawn(Command::new(Path::new("/bin/true"))).unwrap();
        let status = child.wait().unwrap();
        owner.wait_all(Duration::from_secs(5)).unwrap();
        assert_eq!(child.wait().unwrap(), status);
    }

    #[test]
    fn reaper_creation_failure_is_reported_without_blocking_drop() {
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut child = sleeper(&owner).unwrap();
        let error = child
            .defer_reap_with(|_| Err(io::Error::other("thread unavailable")))
            .unwrap_err();
        assert!(error.to_string().contains("may remain a zombie"));
        let started = Instant::now();
        drop(child);
        assert!(started.elapsed() < Duration::from_secs(1));
        owner.kill().unwrap();
        owner.wait_all(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn temporary_reaper_collects_killed_child_without_blocking_drop() {
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut child = sleeper(&owner).unwrap();
        child.kill().unwrap();
        child.defer_reap().unwrap();
        let started = Instant::now();
        drop(child);
        assert!(started.elapsed() < Duration::from_secs(1));
        owner.wait_all(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn wait_all_times_out_then_reaps_after_kill() {
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut child = sleeper(&owner).unwrap();
        let error = owner.wait_all(Duration::from_millis(10)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        owner.kill().unwrap();
        owner.wait_all(Duration::from_secs(5)).unwrap();
        assert!(child.wait().is_ok());
    }

    #[test]
    fn concurrent_child_wait_and_wait_all_share_one_status() {
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut child = sleeper(&owner).unwrap();
        let waiter = thread::spawn(move || child.wait());
        owner.kill().unwrap();
        owner.wait_all(Duration::from_secs(5)).unwrap();
        assert!(waiter.join().unwrap().is_ok());
    }

    #[test]
    fn deliberate_external_reap_is_reported() {
        let owner = Arc::new(Owner::new(Arc::new(())).unwrap());
        let mut child = owner.spawn(Command::new(Path::new("/bin/true"))).unwrap();
        let mut status = 0;
        assert_eq!(
            unsafe { libc::waitpid(child.id() as libc::pid_t, &mut status, 0) },
            child.id() as libc::pid_t,
        );
        let error = owner.wait_all(Duration::from_secs(5)).unwrap_err();
        assert!(error.to_string().contains("reaped outside"));
        assert!(
            child
                .wait()
                .unwrap_err()
                .to_string()
                .contains("reaped outside")
        );
    }
}
