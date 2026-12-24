use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle},
    ptr::null,
    time::Duration,
};

use tokio::{
    signal::windows::{self, CtrlBreak, CtrlC, CtrlClose, CtrlLogoff, CtrlShutdown},
    time::{Interval, interval},
};
use windows_sys::Win32::{
    Foundation::{ERROR_OPERATION_ABORTED, GetLastError, HANDLE, SetLastError},
    System::Console::{
        CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, DISABLE_NEWLINE_AUTO_RETURN, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
        ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleW, STD_ERROR_HANDLE,
        STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    },
};

fn std_handle(stream: STD_HANDLE) -> HANDLE {
    // SAFETY: the call takes no pointer.
    unsafe { GetStdHandle(stream) }
}

/// The mode of `console`, if it is one.
fn mode(console: HANDLE) -> Option<CONSOLE_MODE> {
    let mut mode = 0;
    // SAFETY: a handle that is no console only makes the call fail, and `mode` is writable.
    (unsafe { GetConsoleMode(console, &mut mode) } != 0).then_some(mode)
}

/// Raw mode: keys reach the guest as they are typed, and the guest's escape sequences are drawn.
pub(crate) struct Terminal {
    /// The consoles it changed, with the modes they had.
    changed: Vec<(HANDLE, CONSOLE_MODE)>,
}

impl Terminal {
    pub(crate) fn enter() -> io::Result<Self> {
        let input = std_handle(STD_INPUT_HANDLE);
        let Some(keys) = mode(input) else {
            return Err(io::Error::other(
                "interactive stdin requires a console: run nestlet in Windows Terminal or the classic console, or without -t",
            ));
        };
        // All are read before any changes: two streams can be the same screen.
        let screens = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|stream| {
            let screen = std_handle(stream);
            mode(screen).map(|original| (screen, original))
        });
        let mut terminal = Self {
            changed: Vec::new(),
        };
        // Quick edit is only cleared where the mode reports it: elsewhere it could not be set back.
        terminal.set(
            input,
            keys,
            keys & !(ENABLE_PROCESSED_INPUT
                | ENABLE_LINE_INPUT
                | ENABLE_ECHO_INPUT
                | ENABLE_MOUSE_INPUT
                | ENABLE_QUICK_EDIT_MODE)
                | ENABLE_VIRTUAL_TERMINAL_INPUT,
        )?;
        for (screen, original) in screens.into_iter().flatten() {
            terminal.set(
                screen,
                original,
                original
                    | ENABLE_PROCESSED_OUTPUT
                    | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                    | DISABLE_NEWLINE_AUTO_RETURN,
            )?;
        }
        Ok(terminal)
    }

    fn set(
        &mut self,
        console: HANDLE,
        original: CONSOLE_MODE,
        raw: CONSOLE_MODE,
    ) -> io::Result<()> {
        // SAFETY: the call takes no pointer.
        if unsafe { SetConsoleMode(console, raw) } == 0 {
            return Err(io::Error::other(
                "this console cannot act as a terminal: use Windows Terminal, or turn off \"Use legacy console\" in its properties",
            ));
        }
        self.changed.push((console, original));
        Ok(())
    }

    pub(crate) fn restore(&mut self) -> io::Result<()> {
        while let Some((console, original)) = self.changed.pop() {
            // SAFETY: the call takes no pointer.
            if unsafe { SetConsoleMode(console, original) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Standard input. Rust's takes Ctrl-Z for the end of the input of a console, so a console in raw
/// mode is read directly.
pub(crate) fn input(raw: bool) -> Box<dyn Read> {
    if raw {
        Box::new(Keys {
            console: std_handle(STD_INPUT_HANDLE),
            half: None,
            text: VecDeque::new(),
        })
    } else {
        Box::new(io::stdin().lock())
    }
}

/// The keys of a console, as UTF-8.
struct Keys {
    console: HANDLE,
    /// The first half of a character, whose second half is still to come.
    half: Option<u16>,
    text: VecDeque<u8>,
}

impl Read for Keys {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        while self.text.is_empty() {
            let mut units = [0; 1024];
            let start = match self.half.take() {
                Some(half) => {
                    units[0] = half;
                    1
                }
                None => 0,
            };
            let read = read_keys(self.console, &mut units[start..])?;
            if read == 0 {
                return Ok(0);
            }
            let mut end = start + read;
            if (0xd800..0xdc00).contains(&units[end - 1]) {
                end -= 1;
                self.half = Some(units[end]);
            }
            self.text
                .extend(String::from_utf16_lossy(&units[..end]).into_bytes());
        }
        self.text.read(into)
    }
}

/// Waits for keys and returns how many UTF-16 units it put in `units`.
fn read_keys(console: HANDLE, units: &mut [u16]) -> io::Result<usize> {
    loop {
        let mut read = 0;
        // SAFETY: `units` is writable for the length given and `read` outlives the call.
        let (done, code) = unsafe {
            SetLastError(0);
            let done = ReadConsoleW(
                console,
                units.as_mut_ptr().cast(),
                units.len() as u32,
                &mut read,
                null(),
            );
            (done != 0, GetLastError())
        };
        // Ctrl-Break ends a waiting read with no key.
        match (done, read) {
            (_, 0) if code == ERROR_OPERATION_ABORTED => continue,
            (true, read) => return Ok(read as usize),
            (false, _) => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
}

/// Standard output or error. Rust's console writer refuses bytes that are not UTF-8, so a console
/// is written as the file it also is; its code page is UTF-8 while the CLI runs.
pub(crate) fn output(stderr: bool) -> Box<dyn Write> {
    if stderr {
        console(io::stderr().as_handle()).unwrap_or_else(|| Box::new(io::stderr().lock()))
    } else {
        console(io::stdout().as_handle()).unwrap_or_else(|| Box::new(io::stdout().lock()))
    }
}

fn console(stream: BorrowedHandle<'_>) -> Option<Box<dyn Write>> {
    mode(stream.as_raw_handle())?;
    Some(Box::new(File::from(stream.try_clone_to_owned().ok()?)))
}

/// Rows and columns of the window, if standard output or error is one.
pub(crate) fn window() -> Option<(u32, u32)> {
    [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .find_map(|stream| {
            let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
            // SAFETY: a handle that is no console only makes the call fail; `info` is writable.
            if unsafe { GetConsoleScreenBufferInfo(std_handle(stream), &mut info) } == 0 {
                return None;
            }
            // The window, not the buffer behind it, which holds the scrolled lines too.
            let window = info.srWindow;
            Some((
                (window.Bottom - window.Top + 1) as u32,
                (window.Right - window.Left + 1) as u32,
            ))
        })
}

/// Tells when the window has another size. Windows has no signal for it, so it is asked.
pub(crate) struct Resizes {
    ask: Interval,
    size: Option<(u32, u32)>,
}

impl Resizes {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            ask: interval(Duration::from_millis(250)),
            size: window(),
        })
    }

    pub(crate) async fn next(&mut self) {
        loop {
            self.ask.tick().await;
            let size = window();
            if size != self.size {
                self.size = size;
                return;
            }
        }
    }
}

/// What ends an attachment from outside.
pub(crate) struct Endings {
    ctrl_c: CtrlC,
    ctrl_break: CtrlBreak,
    close: CtrlClose,
    logoff: CtrlLogoff,
    shutdown: CtrlShutdown,
}

impl Endings {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            ctrl_c: windows::ctrl_c()?,
            ctrl_break: windows::ctrl_break()?,
            close: windows::ctrl_close()?,
            logoff: windows::ctrl_logoff()?,
            shutdown: windows::ctrl_shutdown()?,
        })
    }

    pub(crate) async fn next(&mut self) -> &'static str {
        tokio::select! {
            _ = self.ctrl_c.recv() => "attachment interrupted",
            _ = self.ctrl_break.recv() => "attachment interrupted",
            _ = self.close.recv() => "attachment terminated",
            _ = self.logoff.recv() => "attachment terminated",
            _ = self.shutdown.recv() => "attachment terminated",
        }
    }
}
