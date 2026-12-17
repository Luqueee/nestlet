use std::io;

use crate::host_grpc::machines::wire;

pub(super) struct Terminal {
    original: libc::termios,
    active: bool,
}

impl Terminal {
    pub(super) fn enter() -> io::Result<Self> {
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) != 1 {
                return Err(io::Error::other("interactive stdin requires a terminal"));
            }
            let mut original = std::mem::MaybeUninit::uninit();
            if libc::tcgetattr(libc::STDIN_FILENO, original.as_mut_ptr()) != 0 {
                return Err(io::Error::other("cannot read terminal settings"));
            }
            let original = original.assume_init();
            let mut raw = original;
            libc::cfmakeraw(&mut raw);
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                return Err(io::Error::other("cannot set terminal mode"));
            }
            Ok(Self {
                original,
                active: true,
            })
        }
    }

    pub(super) fn restore(&mut self) -> io::Result<()> {
        if self.active {
            if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original) } != 0 {
                return Err(io::Error::other("cannot restore terminal mode"));
            }
            self.active = false;
        }
        Ok(())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub(super) fn size() -> wire::TerminalSize {
    for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        let mut size = std::mem::MaybeUninit::<libc::winsize>::uninit();
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, size.as_mut_ptr()) } == 0 {
            let size = unsafe { size.assume_init() };
            if size.ws_row != 0 && size.ws_col != 0 {
                return wire::TerminalSize {
                    rows: size.ws_row.into(),
                    cols: size.ws_col.into(),
                };
            }
        }
    }
    // A guest PTY can also be requested without attaching a local terminal.
    wire::TerminalSize { rows: 24, cols: 80 }
}
