use super::FileId;
use std::ffi::{OsString, c_void};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, PipeReader, Read, Write};
use std::mem::{size_of, zeroed};
use std::net::{Shutdown, TcpStream};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Child;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use socket2::{Domain, SockAddr, Socket, Type};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_SHARING_VIOLATION, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, GetAce, GetTokenInformation,
    OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_DATA, FILE_STANDARD_INFO, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, FILE_WRITE_EA, FileStandardInfo, GetDiskFreeSpaceExW,
    GetFileInformationByHandle, GetFileInformationByHandleEx, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, TerminateProcess,
};

/// What a child is given as a standard stream.
pub type OwnedFd = OwnedHandle;
/// A descriptor number of a child. A Windows child inherits its three standard streams and
/// nothing else, so there is never one.
pub type RawFd = i32;

/// Bytes of a socket address path, the NUL that ends it included.
pub const SOCKET_PATH_BYTES: usize = 108;

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// A connected Unix socket. The standard library has none on Windows; every call but connecting
/// works on any socket, so its TCP stream carries it.
#[derive(Debug)]
pub struct LocalStream(TcpStream);

impl LocalStream {
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.connect(&SockAddr::unix(path)?)?;
        Ok(Self(socket.into()))
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.0.set_nonblocking(nonblocking)
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(timeout)
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.0.shutdown(how)
    }
}

impl Read for LocalStream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}

impl Write for LocalStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// For the asynchronous runtimes, which only know TCP on Windows.
impl From<LocalStream> for TcpStream {
    fn from(stream: LocalStream) -> Self {
        stream.0
    }
}

/// A listening Unix socket.
#[derive(Debug)]
pub struct LocalListener(Socket);

impl LocalListener {
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.bind(&SockAddr::unix(path)?)?;
        socket.listen(128)?;
        Ok(Self(socket))
    }

    pub fn accept(&self) -> io::Result<(LocalStream, SockAddr)> {
        let (socket, address) = self.0.accept()?;
        Ok((LocalStream(socket.into()), address))
    }

    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.0.set_nonblocking(nonblocking)
    }
}

/// Reads what a child writes without waiting for it.
#[derive(Debug)]
pub struct OutputReader(PipeReader);

impl Read for OutputReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let mut available = 0;
        // SAFETY: the handle is open and only `available` is written.
        let peeked = check(unsafe {
            PeekNamedPipe(
                self.0.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        });
        match peeked {
            Ok(()) if available == 0 => Err(io::ErrorKind::WouldBlock.into()),
            Ok(()) => self.0.read(bytes),
            Err(error) if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            Err(error) => Err(error),
        }
    }
}

/// A pipe for the output of a child. The reader never waits: it answers `WouldBlock`.
pub fn output_pipe() -> io::Result<(OutputReader, OwnedFd)> {
    let (reader, writer) = io::pipe()?;
    Ok((OutputReader(reader), writer.into()))
}

/// The job of this process, once it started a child. A static is never dropped: closing the handle
/// would end this process.
static JOB: OnceLock<OwnedHandle> = OnceLock::new();

/// Put this process in a job object that ends every process in it when its last handle closes.
/// Children start inside the job, and the only handle is this process's: it closes when the
/// process ends, however it ends.
pub(crate) fn end_children_with_host() -> io::Result<()> {
    // SAFETY: the structure is plain data and outlives the call; every result is checked.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ))?;
        check(AssignProcessToJobObject(
            job.as_raw_handle(),
            GetCurrentProcess(),
        ))?;
        JOB.set(job)
            .map_err(|_| io::Error::other("this process already has a job object"))
    }
}

/// Every process this one started, and what those started in turn, with its id.
fn children() -> io::Result<Vec<(u32, OwnedHandle)>> {
    let Some(job) = JOB.get() else {
        return Ok(Vec::new());
    };
    const IDS: usize =
        std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList) / size_of::<usize>();
    let mut list = [0_usize; 1024];
    // SAFETY: the buffer has the size given, and the alignment of the list, whose ids start at
    // `IDS`; every process handle is checked before it is owned.
    unsafe {
        check(QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicProcessIdList,
            list.as_mut_ptr().cast(),
            size_of_val(&list) as u32,
            null_mut(),
        ))?;
        let count = (*list.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>())
            .NumberOfProcessIdsInList as usize;
        let mut children = Vec::with_capacity(count);
        for &id in &list[IDS..IDS + count] {
            let id = id as u32;
            if id == std::process::id() {
                continue;
            }
            let process = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            // It ended since.
            if process.is_null() {
                continue;
            }
            let process = OwnedHandle::from_raw_handle(process);
            let mut ours = 0;
            check(IsProcessInJob(
                process.as_raw_handle(),
                job.as_raw_handle(),
                &mut ours,
            ))?;
            // Another process may have the id by now.
            if ours != 0 {
                children.push((id, process));
            }
        }
        Ok(children)
    }
}

/// End every process this one started, and what those started in turn. Returns how many.
pub fn end_children() -> io::Result<usize> {
    // SAFETY: the handles are open and may end their processes; one that ended refuses it.
    Ok(children()?
        .iter()
        .filter(|(_, process)| unsafe { TerminateProcess(process.as_raw_handle(), 1) } != 0)
        .count())
}

/// Ask `child` to end. Windows has no signal for it: the child is ended.
pub(crate) fn terminate(child: &mut Child) -> io::Result<()> {
    child.kill()
}

/// Windows users have no number, and a Windows host serves one user: they are all this one.
pub fn user_id() -> u32 {
    0
}

/// `path` without links, in the form other programs take: the standard library answers
/// `\\?\C:\…`, which not every program opens and no user writes.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = fs::canonicalize(path)?;
    let mut parts = path.components();
    match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::VerbatimDisk(letter) => {
                let mut plain = PathBuf::from(format!("{}:", letter as char));
                plain.push(parts.as_path());
                Ok(plain)
            }
            _ => Ok(path),
        },
        _ => Ok(path),
    }
}

/// Fill `bytes` from the random source of the system.
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    // SAFETY: the pointer and the length describe `bytes`.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "no random bytes: status {status:#x}"
        )))
    }
}

/// Memory that Windows allocated and `LocalFree` returns.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: allocated by the call that filled it, and freed once.
        unsafe { LocalFree(self.0) };
    }
}

/// `sid` as text.
///
/// # Safety
/// `sid` points to a valid identifier.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: the caller vouches for `sid`, and the text it becomes ends in NUL.
    unsafe {
        check(ConvertSidToStringSidW(sid, &mut text))?;
        let _free = Local(text.cast());
        let length = (0..).take_while(|&at| *text.add(at) != 0).count();
        OsString::from_wide(std::slice::from_raw_parts(text, length))
            .into_string()
            .map_err(|_| io::Error::other("unreadable user identifier"))
    }
}

/// The security identifier of the user of this process, such as `S-1-5-21-…`.
pub fn user_sid() -> io::Result<String> {
    // SAFETY: each buffer is as long as the length given with it and every result is checked.
    unsafe {
        let mut token: HANDLE = null_mut();
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let token = OwnedHandle::from_raw_handle(token);
        // A TOKEN_USER and the largest identifier (68 bytes) after it; u64 for its alignment.
        let mut user = [0u64; 16];
        let mut length = 0;
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of::<[u64; 16]>() as u32,
            &mut length,
        ))?;
        sid_text((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// The owner and access list to create something with.
pub struct Access(Local);

impl Access {
    /// From the text form of Windows (SDDL).
    pub fn new(list: &str) -> io::Result<Self> {
        let text: Vec<u16> = list.encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        // SAFETY: the text ends in NUL and the descriptor is freed once.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        Ok(Self(Local(descriptor)))
    }

    /// This user, as the owner, and nobody else.
    pub fn user_only() -> io::Result<Self> {
        let sid = user_sid()?;
        Self::new(&format!("O:{sid}D:P(A;;GA;;;{sid})"))
    }

    /// What the calls that create something take. It points into `self`, which has to outlive it.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }
}

/// Whether this user owns the open pipe or event `object`, and so created it.
pub fn owned_by_user(object: &impl AsRawHandle) -> io::Result<bool> {
    let (mut owner, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: the handle is open, and the owner points into the descriptor, which is freed last.
    let owner = unsafe {
        let status = GetSecurityInfo(
            object.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let _free = Local(descriptor);
        sid_text(owner)?
    };
    Ok(owner == user_sid()?)
}

const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_READ: u32 = 0x8000_0000;
/// Every right that changes a file or a directory, or who can change it.
pub const CHANGE: u32 = GENERIC_ALL
    | GENERIC_WRITE
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | FILE_DELETE_CHILD;
/// [`CHANGE`] and reading.
pub const READ_OR_CHANGE: u32 = CHANGE | GENERIC_READ | FILE_READ_DATA;

/// Whether the access list of `path` gives any of `rights` to somebody besides this user, the
/// system and administrators. What only its future contents inherit counts too.
pub fn open_to_others(path: &Path, rights: u32) -> io::Result<bool> {
    const ALLOWED: u8 = 0;
    /// An entry with a condition: it has the same fields, and the condition is taken as met.
    const ALLOWED_CALLBACK: u8 = 9;
    let path = wide(path)?;
    let user = user_sid()?;
    // The system, administrators, and whoever creates or owns the file.
    let trusted = [&user, "S-1-5-18", "S-1-5-32-544", "S-1-3-0", "S-1-3-4"];
    let (mut list, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: the path ends in NUL; the list and its entries point into the descriptor, which is
    // freed when this block ends.
    unsafe {
        let status = GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut list,
            null_mut(),
            &mut descriptor,
        );
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let _free = Local(descriptor);
        // Without a list everybody can do everything.
        if list.is_null() {
            return Ok(true);
        }
        for at in 0..u32::from((*list).AceCount) {
            let mut entry = null_mut();
            check(GetAce(list, at, &mut entry))?;
            let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
            if !matches!((*entry).Header.AceType, ALLOWED | ALLOWED_CALLBACK)
                || (*entry).Mask & rights == 0
            {
                continue;
            }
            let who = sid_text((&raw mut (*entry).SidStart).cast())?;
            if !trusted.contains(&who.as_str()) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `path` for a Windows call, NUL included. With its prefix it may pass 260 characters.
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let path = std::path::absolute(path)?;
    let verbatim = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    let mut text: Vec<u16> = if verbatim {
        r"\\?\".encode_utf16().collect()
    } else {
        Vec::new()
    };
    text.extend(path.as_os_str().encode_wide());
    if text.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a path cannot contain a NUL",
        ));
    }
    text.push(0);
    Ok(text)
}

/// Create a directory that only this user, the system and administrators can open. It takes
/// nothing from its parent, and what is created in it gets the same access.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    let sid = user_sid()?;
    let access = Access::new(&format!(
        "O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
    ))?;
    let path = wide(path)?;
    // SAFETY: the path ends in NUL and the access list lives until the directory exists.
    check(unsafe { CreateDirectoryW(path.as_ptr(), &access.attributes()) })
}

/// [`create_private_dir`] for `path` and every parent it lacks; an existing one is left as it is.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    match create_private_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or(error)?;
            create_private_dir_all(parent)?;
            create_private_dir_all(path)
        }
        Err(_) if path.is_dir() => Ok(()),
        result => result,
    }
}

/// Options that create a file only this user can open.
pub trait PrivateFile {
    fn private(&mut self) -> &mut Self;
}

impl PrivateFile for OpenOptions {
    /// Nothing to ask for: the file takes the access of the private directory it is created in.
    fn private(&mut self) -> &mut Self {
        self
    }
}

/// Make a file read-only, for its owner too.
pub fn set_read_only(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions)
}

/// Open a directory, to recognise it later. It can still be renamed and removed.
pub fn open_dir(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

pub fn file_id(file: &File) -> io::Result<FileId> {
    // SAFETY: plain data, written by the call while the handle is open.
    let info = unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = zeroed();
        check(GetFileInformationByHandle(file.as_raw_handle(), &mut info))?;
        info
    };
    Ok((
        info.dwVolumeSerialNumber.into(),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}

/// The identity of what `path` names, links followed.
pub fn path_id(path: &Path) -> io::Result<FileId> {
    file_id(&open_dir(path)?)
}

/// Wait until the contents of the file `path` are on disk. Windows only does it through a handle
/// that can write, which a read-only file denies: flush it before [`set_read_only`].
pub fn sync_file(path: &Path) -> io::Result<()> {
    if fs::metadata(path)?.permissions().readonly() {
        return Ok(());
    }
    OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Nothing to wait for: Windows cannot flush a directory, and NTFS keeps its names in a journal.
pub fn sync_dir(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Rename `from` to `to`, replacing a file. Windows refuses it while any program has the file, or
/// one inside the directory, open, as an antivirus does with every new file for a moment: wait
/// for it to finish.
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    let (from, to) = (from.as_ref(), to.as_ref());
    let started = Instant::now();
    loop {
        let Err(error) = fs::rename(from, to) else {
            return Ok(());
        };
        let held = matches!(
            error.raw_os_error().map(i32::cast_unsigned),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
        );
        // A directory is never replaced, and Windows says so with the same error.
        if !held || to.is_dir() || started.elapsed() > Duration::from_secs(10) {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Bytes this user can still write to the volume of `path`, a directory.
pub fn free_space(path: &Path) -> io::Result<u64> {
    let path = wide(path)?;
    let mut free = 0;
    // SAFETY: the path ends in NUL and only `free` is written.
    check(unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, null_mut(), null_mut()) })?;
    Ok(free)
}

/// Bytes a file takes on disk; less than its length when it has holes.
pub fn allocated(file: &File) -> io::Result<u64> {
    // SAFETY: the length is that of the structure, which is plain data.
    let info = unsafe {
        let mut info: FILE_STANDARD_INFO = zeroed();
        check(GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        ))?;
        info
    };
    Ok(info.AllocationSize as u64)
}

pub fn is_executable(meta: &Metadata) -> bool {
    meta.is_file()
}

pub fn read_exact_at(file: &File, mut bytes: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_read(bytes, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => {
                bytes = &mut bytes[count..];
                offset += count as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    /// Ending them all would end the children of the other tests too.
    #[test]
    fn a_process_finds_the_ones_it_started_and_not_itself() {
        let mut ping = Command::new("ping");
        ping.args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null());
        let mut child = crate::spawner::spawn(ping).unwrap();
        let ids = || -> Vec<u32> { children().unwrap().iter().map(|(id, _)| *id).collect() };
        assert!(ids().contains(&child.id()));
        assert!(!ids().contains(&std::process::id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// The owner and the access list of `path`, as text.
    fn access(path: &Path) -> String {
        let path = wide(path).unwrap();
        let (mut descriptor, mut text) = (null_mut(), null_mut());
        let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        unsafe {
            let read = GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                what,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            );
            assert_eq!(read, 0, "{}", io::Error::from_raw_os_error(read as i32));
            let _descriptor = Local(descriptor);
            check(ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                what,
                &mut text,
                null_mut(),
            ))
            .unwrap();
            let _text = Local(text.cast());
            let length = (0..).take_while(|&at| *text.add(at) != 0).count();
            String::from_utf16(std::slice::from_raw_parts(text, length)).unwrap()
        }
    }

    #[test]
    fn a_private_directory_and_its_files_are_only_for_the_user_and_administrators() {
        let root = std::env::temp_dir().join(format!("nestlet-private-{}", std::process::id()));
        let dir = root.join("parent").join("dir");
        create_private_dir_all(&dir).unwrap();
        // An existing directory is no error, and creating exactly one that exists is.
        create_private_dir_all(&dir).unwrap();
        assert_eq!(
            create_private_dir(&dir).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let sid = user_sid().unwrap();
        // The built-in administrator is shown by its short name.
        let user = if sid.ends_with("-500") { "LA" } else { &sid };
        let file = dir.join("file");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .private()
            .open(&file)
            .unwrap();
        for (path, inherited) in [(&root, ""), (&dir, ""), (&file, "ID")] {
            let text = access(path);
            let (owner, entries) = text.split_once("D:").unwrap();
            // Windows picks the owner of the file: the user, or its administrators group.
            if inherited.is_empty() {
                assert_eq!(owner, format!("O:{user}"), "{path:?}");
                assert!(entries.starts_with('P'), "{path:?} inherits: {text}");
            }
            let mut who: Vec<&str> = entries
                .split('(')
                .skip(1)
                .map(|entry| {
                    let entry = entry.trim_end_matches(')');
                    let fields: Vec<&str> = entry.split(';').collect();
                    assert_eq!((fields[0], fields[2]), ("A", "FA"), "{path:?}: {text}");
                    assert_eq!(fields[1].contains("ID"), !inherited.is_empty(), "{text}");
                    fields[5]
                })
                .collect();
            who.sort_unstable();
            let mut expected = vec!["BA", "SY", user];
            expected.sort_unstable();
            assert_eq!(who, expected, "{path:?}: {text}");
            assert!(!open_to_others(path, READ_OR_CHANGE).unwrap(), "{text}");
        }
        // Opened by hand: `Users` may read the file, and write to the directory.
        for (path, right, only_read) in [
            (&file, "*S-1-5-32-545:R", true),
            (&dir, "*S-1-5-32-545:(OI)(CI)M", false),
        ] {
            let output = Command::new("icacls")
                .arg(path)
                .args(["/grant", right])
                .output();
            assert!(output.unwrap().status.success());
            assert!(open_to_others(path, READ_OR_CHANGE).unwrap());
            assert_eq!(open_to_others(path, CHANGE).unwrap(), !only_read);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn output_is_read_without_waiting_and_ends_with_its_writer() {
        let (mut reader, writer) = output_pipe().unwrap();
        let mut bytes = [0; 8];
        assert_eq!(
            reader.read(&mut bytes).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut writer = File::from(writer);
        writer.write_all(b"hi").unwrap();
        assert_eq!(reader.read(&mut bytes).unwrap(), 2);
        assert_eq!(&bytes[..2], b"hi");
        drop(writer);
        assert_eq!(reader.read(&mut bytes).unwrap(), 0);
    }

    #[test]
    fn a_directory_is_renamed_once_nobody_has_its_files_open() {
        let root = std::env::temp_dir().join(format!("nestlet-rename-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let (from, to) = (root.join("from"), root.join("to"));
        fs::create_dir(&from).unwrap();
        fs::write(from.join("file"), "x").unwrap();
        let held = File::open(from.join("file")).unwrap();
        assert!(fs::rename(&from, &to).is_err(), "Windows allows it now");
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        rename(&from, &to).unwrap();
        holder.join().unwrap();
        // Another directory in its place is an answer, not a reason to wait.
        fs::create_dir(&from).unwrap();
        let started = Instant::now();
        assert!(rename(&from, &to).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        fs::remove_dir_all(root).unwrap();
    }

    const PID_FILE: &str = "NESTLET_JOB_TEST_PID_FILE";

    /// Body of the helper process of [`a_child_ends_with_its_host`]; does nothing otherwise.
    #[test]
    fn helper_process() {
        let Some(file) = std::env::var_os(PID_FILE) else {
            return;
        };
        let mut command = Command::new("ping");
        command
            .args(["-n", "300", "127.0.0.1"])
            .stdout(std::process::Stdio::null());
        let mut child = crate::spawn_owned(command).unwrap();
        let staged = Path::new(&file).with_extension("tmp");
        std::fs::write(&staged, child.id().to_string()).unwrap();
        std::fs::rename(staged, file).unwrap();
        // Stays here until the parent test kills this process.
        child.wait().unwrap();
    }

    #[test]
    fn a_child_ends_with_its_host() {
        let file = std::env::temp_dir().join(format!("nestlet-job-{}", std::process::id()));
        let mut helper = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sys::windows::tests::helper_process"])
            .env(PID_FILE, &file)
            .spawn()
            .unwrap();
        let started = Instant::now();
        let pid: u32 = loop {
            match std::fs::read_to_string(&file) {
                Ok(pid) => break pid.parse().unwrap(),
                Err(_) => assert!(started.elapsed() < Duration::from_secs(20)),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let child = unsafe {
            let child = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            assert!(!child.is_null(), "{}", io::Error::last_os_error());
            OwnedHandle::from_raw_handle(child)
        };
        let ended = |wait| unsafe { WaitForSingleObject(child.as_raw_handle(), wait) } == 0;
        assert!(!ended(0), "the child ended before its host");
        helper.kill().unwrap();
        helper.wait().unwrap();
        assert!(ended(5_000), "the child outlived its host");
        std::fs::remove_file(&file).unwrap();
    }
}
