use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

fn directory(parent: libc::c_int, name: &CStr) -> io::Result<OwnedFd> {
    unsafe {
        if libc::mkdirat(parent, name.as_ptr(), 0o755) != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EEXIST) {
                return Err(error);
            }
        }
        let fd = libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

// Called after fork: only syscalls and stack-allocated values are permitted here.
pub(super) fn mount_workspace(root: &CStr) -> io::Result<()> {
    unsafe {
        if libc::unshare(libc::CLONE_NEWNS) != 0
            || libc::mount(
                std::ptr::null(),
                c"/".as_ptr(),
                std::ptr::null(),
                libc::MS_PRIVATE | libc::MS_REC,
                std::ptr::null(),
            ) != 0
            // The image root is a directory of the workspace disk; as its own mount, `df /` and
            // `/proc/mounts` have an entry for `/`.
            || libc::mount(
                root.as_ptr(),
                root.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND | libc::MS_REC,
                std::ptr::null(),
            ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        let root_fd = libc::open(
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        );
        if root_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let root_fd = OwnedFd::from_raw_fd(root_fd);
        let dev = directory(root_fd.as_raw_fd(), c"dev")?;
        let proc = directory(root_fd.as_raw_fd(), c"proc")?;

        // /sys belongs to the controlled boot guest; the mount is private to this child.
        if libc::mount(
            c"tmpfs".as_ptr(),
            c"/sys".as_ptr(),
            c"tmpfs".as_ptr(),
            libc::MS_NOSUID | libc::MS_NOEXEC,
            c"mode=0755".as_ptr().cast(),
        ) != 0
            || libc::chdir(c"/sys".as_ptr()) != 0
        {
            return Err(io::Error::last_os_error());
        }
        for (name, major, minor) in [
            (c"null", 1, 3),
            (c"zero", 1, 5),
            (c"full", 1, 7),
            (c"random", 1, 8),
            (c"urandom", 1, 9),
            (c"tty", 5, 0),
        ] {
            if libc::mknodat(
                libc::AT_FDCWD,
                name.as_ptr(),
                libc::S_IFCHR | 0o666,
                libc::makedev(major, minor),
            ) != 0
                || libc::fchmodat(libc::AT_FDCWD, name.as_ptr(), 0o666, 0) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        for (target, name) in [
            (c"pts/ptmx", c"ptmx"),
            (c"/proc/self/fd", c"fd"),
            (c"/proc/self/fd/0", c"stdin"),
            (c"/proc/self/fd/1", c"stdout"),
            (c"/proc/self/fd/2", c"stderr"),
        ] {
            if libc::symlink(target.as_ptr(), name.as_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        // Each is its own mount, so the read-only remount of `/dev` below leaves it writable.
        for (kind, name, flags, options) in [
            (
                c"tmpfs",
                c"shm",
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                c"mode=1777",
            ),
            (
                c"devpts",
                c"pts",
                libc::MS_NOSUID | libc::MS_NOEXEC,
                c"newinstance,ptmxmode=0666,mode=0620,gid=5",
            ),
        ] {
            if libc::mkdir(name.as_ptr(), 0o755) != 0
                || libc::mount(
                    kind.as_ptr(),
                    name.as_ptr(),
                    kind.as_ptr(),
                    flags,
                    options.as_ptr().cast(),
                ) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        if libc::mount(
            std::ptr::null(),
            c".".as_ptr(),
            std::ptr::null(),
            libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NOEXEC,
            std::ptr::null(),
        ) != 0
            || libc::fchdir(dev.as_raw_fd()) != 0
            || libc::mount(
                c"/sys".as_ptr(),
                c".".as_ptr(),
                std::ptr::null(),
                libc::MS_MOVE,
                std::ptr::null(),
            ) != 0
            || libc::fchdir(proc.as_raw_fd()) != 0
            || libc::mount(
                c"proc".as_ptr(),
                c".".as_ptr(),
                c"proc".as_ptr(),
                libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                c"hidepid=2".as_ptr().cast(),
            ) != 0
            || libc::fchdir(root_fd.as_raw_fd()) != 0
            // Stacked over the namespace's root: whoever joins this mount namespace with `setns`
            // (`docker exec`, `nsenter`) then lands in the image, not in the boot initramfs.
            || libc::mount(
                c".".as_ptr(),
                c"/".as_ptr(),
                std::ptr::null(),
                libc::MS_MOVE,
                std::ptr::null(),
            ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

// Called after fork, before dropping root: `/dev/stdout` and `/dev/fd/N` reopen the file behind a
// standard stream, which the kernel allows only to its owner. The shared null device stays root's.
pub(super) fn own_stdio(uid: u32) -> io::Result<()> {
    for fd in 0..3 {
        let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(fd, info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let info = unsafe { info.assume_init() };
        if info.st_mode & libc::S_IFMT == libc::S_IFCHR && info.st_rdev == libc::makedev(1, 3) {
            continue;
        }
        if unsafe { libc::fchown(fd, uid, u32::MAX) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

// File ownership/access, process ownership/signals and binding ports below 1024.
const STATISTICS_CAPS: u32 =
    (1 << 0) | (1 << 1) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 10);

// Called before dropping uid, while CAP_SETPCAP is still available.
pub(super) fn restrict_bounding() -> io::Result<()> {
    for cap in 0..64 {
        if u64::from(STATISTICS_CAPS) & (1u64 << cap) == 0
            && unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0) } != 0
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EINVAL) {
                break;
            }
            return Err(error);
        }
    }
    Ok(())
}

pub(super) fn restrict_effective(uid: u32) -> io::Result<()> {
    #[repr(C)]
    struct Header {
        version: u32,
        pid: i32,
    }
    #[repr(C)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    let mut header = Header {
        version: 0x20080522,
        pid: 0,
    };
    let caps = if uid == 0 { STATISTICS_CAPS } else { 0 };
    let data = [
        Data {
            effective: caps,
            permitted: caps,
            inheritable: 0,
        },
        Data {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        },
    ];
    if unsafe { libc::syscall(libc::SYS_capset, &mut header, data.as_ptr()) } != 0
        || unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
