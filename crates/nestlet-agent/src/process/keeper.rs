use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

pub(super) struct Keeper(libc::pid_t);

impl Drop for Keeper {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.0, libc::SIGKILL);
            while libc::waitpid(self.0, std::ptr::null_mut(), 0) < 0 {
                if *libc::__errno_location() != libc::EINTR {
                    break;
                }
            }
        }
    }
}

// The boot procfs remains mounted here and reports PIDs as seen by the observer.
pub(super) fn observed_pid() -> io::Result<u32> {
    let mut path = [0u8; 32];
    let n = unsafe { libc::readlink(c"/proc/self".as_ptr(), path.as_mut_ptr().cast(), path.len()) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let invalid = || io::Error::from_raw_os_error(libc::EINVAL);
    if n == 0 || n as usize == path.len() {
        return Err(invalid());
    }
    path[..n as usize].iter().try_fold(0u32, |pid, &digit| {
        if !digit.is_ascii_digit() {
            return Err(invalid());
        }
        pid.checked_mul(10)
            .and_then(|v| v.checked_add(u32::from(digit - b'0')))
            .ok_or_else(invalid)
    })
}

// Must run on a disposable OS thread: CLONE_NEWPID affects its future children.
pub(super) fn start(root: &CStr) -> io::Result<Keeper> {
    unsafe {
        if libc::unshare(libc::CLONE_NEWPID) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut fds = [0; 2];
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return Err(io::Error::last_os_error());
        }
        let read = OwnedFd::from_raw_fd(fds[0]);
        let write = OwnedFd::from_raw_fd(fds[1]);
        let pid = libc::fork();
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            let fd = write.as_raw_fd();
            let mut mask: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut mask);
            libc::sigaddset(&mut mask, libc::SIGCHLD);
            if libc::sigprocmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut()) != 0
                || libc::chroot(root.as_ptr()) != 0
                || libc::chdir(c"/".as_ptr()) != 0
                || libc::setgroups(0, std::ptr::null()) != 0
                || libc::setgid(65534) != 0
                || libc::setuid(65534) != 0
                || libc::prctl(libc::PR_SET_DUMPABLE, 0) != 0
                || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::prctl(libc::PR_SET_NAME, c"nestlet-init".as_ptr()) != 0
                || (fd > 0
                    && libc::syscall(libc::SYS_close_range, 0u32, (fd - 1) as u32, 0u32) != 0)
                || libc::syscall(libc::SYS_close_range, (fd + 1) as u32, u32::MAX, 0u32) != 0
                || libc::write(fd, [1u8].as_ptr().cast(), 1) != 1
            {
                libc::_exit(127);
            }
            libc::close(fd);
            loop {
                while libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) > 0 {}
                libc::sigwaitinfo(&mask, std::ptr::null_mut());
            }
        }
        let guard = Keeper(pid);
        drop(write);
        let mut ready = 0u8;
        loop {
            let n = libc::read(read.as_raw_fd(), (&mut ready as *mut u8).cast(), 1);
            if n == 1 && ready == 1 {
                return Ok(guard);
            }
            if n < 0 && *libc::__errno_location() == libc::EINTR {
                continue;
            }
            return Err(io::Error::other("PID namespace keeper failed"));
        }
    }
}
