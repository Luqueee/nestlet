use std::ffi::CString;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::Mutex;

use nestlet_protocol::v3;

const MOUNT: &str = "/run/nestlet-workspace";
const ROOT: &str = "/run/nestlet-workspace/rootfs";
const IDENTITY_FILE_LIMIT: u64 = 1024 * 1024;
const METADATA_SIZE_LIMIT: u64 = 20;
static MOUNTED: Mutex<bool> = Mutex::new(false);

pub(crate) struct WorkspaceContext {
    pub(crate) request: nestlet_protocol::v3::StartRequest,
    pub(crate) root: CString,
    pub(crate) uid: u32,
    pub(crate) gid: u32,
    pub(crate) groups: Vec<u32>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn enable_loopback() -> io::Result<()> {
    // Loopback belongs to the guest, even when QEMU has no external NIC.
    let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
    let mut interface: libc::ifreq = unsafe { std::mem::zeroed() };
    interface.ifr_name[0] = b'l' as libc::c_char;
    interface.ifr_name[1] = b'o' as libc::c_char;
    unsafe {
        if libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFFLAGS as _, &mut interface) < 0 {
            return Err(io::Error::last_os_error());
        }
        let up = libc::IFF_UP as libc::c_short;
        if interface.ifr_ifru.ifru_flags & up == 0 {
            interface.ifr_ifru.ifru_flags |= up;
            if libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS as _, &interface) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

fn mount_workspace() -> io::Result<()> {
    let mut mounted = MOUNTED
        .lock()
        .map_err(|_| io::Error::other("workspace mount lock poisoned"))?;
    if *mounted {
        return Ok(());
    }
    enable_loopback()?;
    std::fs::create_dir_all(MOUNT)?;
    if !Path::new("/proc/self").exists() {
        std::fs::create_dir_all("/proc")?;
        if unsafe {
            libc::mount(
                c"proc".as_ptr(),
                c"/proc".as_ptr(),
                c"proc".as_ptr(),
                0,
                std::ptr::null(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let device = c"/dev/vdb";
    let target = CString::new(MOUNT).unwrap();
    if unsafe {
        libc::mount(
            device.as_ptr(),
            target.as_ptr(),
            c"ext4".as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV,
            // Else the kernel writes the unused inode tables, and the disk's overlay grows by them.
            c"noinit_itable".as_ptr().cast(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    *mounted = true;
    Ok(())
}

/// The root of the prepared workspace, mounting it first when needed.
pub(crate) fn mounted_root() -> io::Result<CString> {
    mount_workspace()?;
    Ok(CString::new(ROOT).unwrap())
}

pub(crate) fn dns_resolver(
    request: &v3::ConfigureNetworkRequest,
) -> io::Result<std::net::Ipv4Addr> {
    request
        .workspace_dns_ipv4
        .parse()
        .map_err(|_| invalid("invalid IPv4 resolver"))
}

pub(crate) fn initialize_dns(resolver: std::net::Ipv4Addr) -> io::Result<()> {
    mount_workspace()?;
    initialize_dns_at(Path::new(ROOT), resolver)
}

fn initialize_dns_at(root: &Path, resolver: std::net::Ipv4Addr) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;

    let root = CString::new(root.as_os_str().as_bytes()).map_err(|_| invalid("invalid root"))?;
    let fd = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let root = unsafe { OwnedFd::from_raw_fd(fd) };
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let how = OpenHow {
        flags: (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: 0x10 | 0x02,
    };
    let open_etc = || unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            c"etc".as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        ) as i32
    };
    let mut fd = open_etc();
    if fd < 0 && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
        if unsafe { libc::mkdirat(root.as_raw_fd(), c"etc".as_ptr(), 0o755) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        fd = open_etc();
    }
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let etc = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut existing = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            etc.as_raw_fd(),
            c"resolv.conf".as_ptr(),
            existing.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.kind() != io::ErrorKind::NotFound {
        return Err(error);
    }
    let fd = unsafe {
        libc::openat(
            etc.as_raw_fd(),
            c".".as_ptr(),
            libc::O_TMPFILE | libc::O_WRONLY | libc::O_CLOEXEC,
            0o644,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    writeln!(file, "nameserver {resolver}")?;
    let result = unsafe {
        libc::linkat(
            file.as_raw_fd(),
            c"".as_ptr(),
            etc.as_raw_fd(),
            c"resolv.conf".as_ptr(),
            libc::AT_EMPTY_PATH,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    Ok(())
}

fn read_bounded(reader: impl Read, limit: u64, name: &str) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(invalid(format!("{name} exceeds {limit} bytes")));
    }
    Ok(data)
}

fn read_optional(root: &std::ffi::CStr, path: &std::ffi::CStr) -> io::Result<String> {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let fd = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let root = unsafe { OwnedFd::from_raw_fd(fd) };
    const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
    const RESOLVE_IN_ROOT: u64 = 0x10;
    let how = OpenHow {
        flags: (libc::O_RDONLY | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: RESOLVE_IN_ROOT | RESOLVE_NO_MAGICLINKS,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            path.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(String::new())
        } else {
            Err(error)
        };
    }
    let file = unsafe { std::fs::File::from_raw_fd(fd as i32) };
    let data = read_bounded(file, IDENTITY_FILE_LIMIT, &path.to_string_lossy())?;
    String::from_utf8(data).map_err(|e| invalid(e.to_string()))
}

/// The user and group ids `user` (`name[:group]`, names or numbers, empty for root) selects, read
/// from the account files of the guest's own root filesystem.
pub(crate) fn guest_identity(user: &str) -> io::Result<(u32, u32, Vec<u32>)> {
    identity(c"/", user)
}

fn identity(root: &std::ffi::CStr, user: &str) -> io::Result<(u32, u32, Vec<u32>)> {
    let mut parts = if user.is_empty() { "0" } else { user }.split(':');
    let name = parts.next().unwrap();
    let group = parts.next();
    if name.is_empty() || group == Some("") || parts.next().is_some() {
        return Err(invalid("invalid image user"));
    }
    let passwd = read_optional(root, c"/etc/passwd")?;
    let entry = passwd
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split(':').collect();
            (fields.len() >= 4 && (fields[0] == name || fields[2] == name)).then_some(fields)
        })
        .next();
    let uid = match name.parse::<u32>() {
        Ok(uid) => uid,
        Err(_) => entry
            .as_ref()
            .and_then(|v| v[2].parse().ok())
            .ok_or_else(|| invalid("unknown workspace user"))?,
    };
    let default_gid = entry.as_ref().and_then(|v| v[3].parse().ok()).unwrap_or(0);
    let groups_file = read_optional(root, c"/etc/group")?;
    let gid = match group {
        None => default_gid,
        Some(value) => match value.parse::<u32>() {
            Ok(gid) => gid,
            Err(_) => groups_file
                .lines()
                .filter_map(|line| {
                    let mut f = line.split(':');
                    let n = f.next()?;
                    f.next()?;
                    let id = f.next()?;
                    (n == value).then(|| id.parse().ok()).flatten()
                })
                .next()
                .ok_or_else(|| invalid("unknown workspace group"))?,
        },
    };
    let mut groups = Vec::new();
    if group.is_none()
        && let Some(entry) = entry
    {
        for line in groups_file.lines() {
            let mut fields = line.split(':');
            let _ = fields.next();
            let _ = fields.next();
            let id = fields.next().and_then(|v| v.parse::<u32>().ok());
            let members = fields.next().unwrap_or("");
            if let Some(id) = id
                && id != gid
                && members.split(',').any(|v| v == entry[0])
                && !groups.contains(&id)
            {
                groups.push(id);
            }
        }
    }
    Ok((uid, gid, groups))
}

pub(crate) fn prepare(request: v3::StartRequest) -> io::Result<WorkspaceContext> {
    if request.root != v3::ProcessRoot::Workspace as i32 {
        return Err(invalid("workspace root required"));
    }
    if request.argv.is_empty() || request.argv[0].is_empty() {
        return Err(invalid("executable is required"));
    }
    if request.argv.iter().any(|arg| arg.as_bytes().contains(&0)) {
        return Err(invalid("argv contains NUL"));
    }
    mount_workspace()?;
    let metadata_size_file =
        std::fs::File::open(Path::new(MOUNT).join("nestlet-oci-metadata.size"))?;
    let metadata_size = read_bounded(metadata_size_file, METADATA_SIZE_LIMIT, "OCI metadata size")?;
    let metadata_size = std::str::from_utf8(&metadata_size)
        .map_err(|e| invalid(format!("invalid OCI metadata size: {e}")))?
        .parse::<u64>()
        .map_err(|e| invalid(format!("invalid OCI metadata size: {e}")))?;
    let metadata_file = std::fs::File::open(Path::new(MOUNT).join("nestlet-oci-metadata.json"))?;
    let metadata = read_bounded(metadata_file, metadata_size, "OCI metadata")?;
    if metadata.len() as u64 != metadata_size {
        return Err(invalid("OCI metadata size does not match prepared size"));
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&metadata).map_err(|e| invalid(e.to_string()))?;
    let image = &metadata["config"]["config"];
    let mut env = Vec::<nestlet_protocol::v3::Env>::new();
    if let Some(value) = image.get("Env").filter(|v| !v.is_null()) {
        let values = value
            .as_array()
            .ok_or_else(|| invalid("invalid image environment"))?;
        for value in values {
            let value = value
                .as_str()
                .ok_or_else(|| invalid("invalid image environment"))?;
            let (key, value) = value
                .split_once('=')
                .ok_or_else(|| invalid("invalid image environment"))?;
            if key.is_empty() || key.as_bytes().contains(&0) || value.as_bytes().contains(&0) {
                return Err(invalid("invalid image environment entry"));
            }
            env.retain(|entry| entry.key != key);
            env.push(nestlet_protocol::v3::Env {
                key: key.into(),
                value: value.into(),
            });
        }
    }
    let image_env_len = env.len();
    for value in request.proxy_env {
        if value.key.is_empty()
            || value.key.contains('=')
            || value.key.as_bytes().contains(&0)
            || value.value.as_bytes().contains(&0)
        {
            return Err(invalid("invalid proxy environment entry"));
        }
        if !env[..image_env_len]
            .iter()
            .any(|entry| entry.key.eq_ignore_ascii_case(&value.key))
        {
            env.push(nestlet_protocol::v3::Env {
                key: value.key,
                value: value.value,
            });
        }
    }
    for value in &request.env {
        if ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"]
            .iter()
            .any(|key| value.key.eq_ignore_ascii_case(key))
        {
            env.retain(|entry| !entry.key.eq_ignore_ascii_case(&value.key));
        }
    }
    for value in request.env {
        if value.key.is_empty()
            || value.key.contains('=')
            || value.key.as_bytes().contains(&0)
            || value.value.as_bytes().contains(&0)
        {
            return Err(invalid("invalid environment entry"));
        }
        env.retain(|entry| entry.key != value.key);
        env.push(nestlet_protocol::v3::Env {
            key: value.key,
            value: value.value,
        });
    }
    let image_cwd = match image.get("WorkingDir").filter(|v| !v.is_null()) {
        Some(v) => v
            .as_str()
            .ok_or_else(|| invalid("invalid image working directory"))?,
        None => "",
    };
    let cwd = request
        .cwd
        .unwrap_or_else(|| if image_cwd.is_empty() { "/" } else { image_cwd }.to_owned());
    if !cwd.starts_with('/') || cwd.as_bytes().contains(&0) {
        return Err(invalid(
            "workspace cwd must be an absolute path without NUL",
        ));
    }
    let image_user = match image.get("User").filter(|v| !v.is_null()) {
        Some(v) => v.as_str().ok_or_else(|| invalid("invalid image user"))?,
        None => "",
    };
    let user = request.user.unwrap_or_else(|| image_user.to_owned());
    let (uid, gid, groups) = identity(&CString::new(ROOT).unwrap(), &user)?;
    Ok(WorkspaceContext {
        request: nestlet_protocol::v3::StartRequest {
            argv: request.argv,
            cwd: Some(cwd),
            env,
            ignore_output: request.ignore_output,
            root: v3::ProcessRoot::Workspace as i32,
            user: None,
            proxy_env: Vec::new(),
        },
        root: CString::new(ROOT).unwrap(),
        uid,
        gid,
        groups,
    })
}

#[cfg(test)]
#[path = "../../../tests/unit/workspace.rs"]
mod tests;
