use std::io::{self, Read, Write};

use tokio::signal::unix::{Signal, SignalKind, signal};

pub(crate) struct Terminal {
    original: libc::termios,
    active: bool,
}

impl Terminal {
    pub(crate) fn enter() -> io::Result<Self> {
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

    pub(crate) fn restore(&mut self) -> io::Result<()> {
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

/// Standard input: raw mode already makes it give the keys as they are.
pub(crate) fn input(_raw: bool) -> Box<dyn Read> {
    Box::new(io::stdin().lock())
}

/// Standard output or error, which take any bytes.
pub(crate) fn output(stderr: bool) -> Box<dyn Write> {
    if stderr {
        Box::new(io::stderr().lock())
    } else {
        Box::new(io::stdout().lock())
    }
}

/// Rows and columns of the window that standard input or output is, if one of them is any.
pub(crate) fn window() -> Option<(u32, u32)> {
    for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        let mut size = std::mem::MaybeUninit::<libc::winsize>::uninit();
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, size.as_mut_ptr()) } == 0 {
            let size = unsafe { size.assume_init() };
            if size.ws_row != 0 && size.ws_col != 0 {
                return Some((size.ws_row.into(), size.ws_col.into()));
            }
        }
    }
    None
}

/// Tells when the window may have another size.
pub(crate) struct Resizes(Signal);

impl Resizes {
    pub(crate) fn new() -> io::Result<Self> {
        signal(SignalKind::window_change()).map(Self)
    }

    pub(crate) async fn next(&mut self) {
        self.0.recv().await;
    }
}

/// What ends an attachment from outside.
pub(crate) struct Endings {
    interrupt: Signal,
    terminate: Signal,
    hangup: Signal,
}

impl Endings {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            hangup: signal(SignalKind::hangup())?,
        })
    }

    pub(crate) async fn next(&mut self) -> &'static str {
        tokio::select! {
            _ = self.interrupt.recv() => "attachment interrupted",
            _ = self.terminate.recv() => "attachment terminated",
            _ = self.hangup.recv() => "attachment terminated",
        }
    }
}
