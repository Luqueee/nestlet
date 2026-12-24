//! Sign-out, restart and shutdown of Windows. The host stops its machines first: one that dies
//! instead loses the kept machines that ran.
//!
//! Only a process with a top-level window is asked about them; a message-only window is not, and the
//! console events of them stop once `user32` is loaded.

use std::{cell::OnceCell, io, mem::zeroed, ptr::null, ptr::null_mut, time::Duration};

use tokio::sync::mpsc;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy},
            Threading::SetProcessShutdownParameters,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
            WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
        },
    },
    core::w,
};

/// Windows ends the processes of a session from the highest level down. Above the default 0x280,
/// which QEMU and `nestlet-net` keep, the host is asked first and they still run while it stops
/// its machines. The highest level an application may take.
const ASKED_FIRST: u32 = 0x3FF;

pub(crate) struct SessionEnd {
    /// A message when the session ends.
    pub(crate) ending: mpsc::Receiver<()>,
    /// Windows is held back while this lives: drop it once the host has stopped.
    pub(crate) _running: std::sync::mpsc::Sender<()>,
}

/// What the window procedure needs, on the thread of the window.
struct Host {
    ending: mpsc::Sender<()>,
    stopped: std::sync::mpsc::Receiver<()>,
    limit: Duration,
}

thread_local! {
    static HOST: OnceCell<Host> = const { OnceCell::new() };
}

/// Watch for the end of the session, which is held back for at most `limit`.
pub(crate) fn watch(limit: Duration) -> io::Result<SessionEnd> {
    // SAFETY: plain values.
    if unsafe { SetProcessShutdownParameters(ASKED_FIRST, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let (ending, ending_receiver) = mpsc::channel(1);
    let (running, stopped) = std::sync::mpsc::channel();
    let (ready, started) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("nestlet-session".into())
        .spawn(move || {
            HOST.with(|host| {
                host.get_or_init(|| Host {
                    ending,
                    stopped,
                    limit,
                });
            });
            let window = create_window();
            let created = window.is_ok();
            let _ = ready.send(window);
            if !created {
                return;
            }
            // SAFETY: plain data, written by the call that reads it next.
            unsafe {
                let mut message: MSG = zeroed();
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    DispatchMessageW(&message);
                }
            }
        })?;
    started
        .recv()
        .unwrap_or_else(|_| Err(io::Error::other("its thread ended")))
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("cannot watch for sign-out and shutdown: {error}"),
            )
        })?;
    Ok(SessionEnd {
        ending: ending_receiver,
        _running: running,
    })
}

/// The window Windows asks. It is never shown, and lives as long as the process.
fn create_window() -> io::Result<()> {
    let name = w!("nestletd");
    // SAFETY: the name is static and ends in NUL, and the procedure has the signature of one.
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: name,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let window = CreateWindowExW(
            0,
            name,
            name,
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_QUERYENDSESSION => {
            // Without a reason, Windows ends a process with no visible window after 5 seconds.
            // SAFETY: the window is this one and the text is static.
            unsafe { ShutdownBlockReasonCreate(window, w!("Stopping Nestlet machines")) };
            1
        }
        WM_ENDSESSION => {
            // Zero: another program cancelled the end of the session, and the host goes on.
            if wparam != 0 {
                HOST.with(|host| {
                    if let Some(host) = host.get() {
                        // Full when the host was told already.
                        let _ = host.ending.try_send(());
                        // Windows may end this process as soon as this returns.
                        let _ = host.stopped.recv_timeout(host.limit);
                    }
                });
            }
            // SAFETY: the window is this one.
            unsafe { ShutdownBlockReasonDestroy(window) };
            0
        }
        // `taskkill` sends this, and the window has to stay.
        WM_CLOSE => 0,
        // SAFETY: the message is passed on as it came.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}
