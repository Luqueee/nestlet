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
        for (name, minor) in [(c"null", 3), (c"zero", 5), (c"random", 8), (c"urandom", 9)] {
            if libc::mknodat(
                libc::AT_FDCWD,
                name.as_ptr(),
                libc::S_IFCHR | 0o666,
                libc::makedev(1, minor),
            ) != 0
                || libc::fchmodat(libc::AT_FDCWD, name.as_ptr(), 0o666, 0) != 0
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
                c"hidepid=2,subset=pid".as_ptr().cast(),
            ) != 0
            || libc::fchdir(root_fd.as_raw_fd()) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
