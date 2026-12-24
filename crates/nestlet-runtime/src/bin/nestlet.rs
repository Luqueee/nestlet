#[tokio::main(flavor = "current_thread")]
async fn main() {
    #[cfg(windows)]
    console::prepare();
    let code = match nestlet_runtime::cli(std::env::args_os().skip(1)).await {
        Ok(code) => i32::from(code),
        Err(error) => {
            use std::io::IsTerminal;
            if std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
                eprintln!("\x1b[31mERROR\x1b[0m nestlet: {error}");
            } else {
                eprintln!("nestlet: {error}");
            }
            1
        }
    };
    #[cfg(windows)]
    console::restore();
    std::process::exit(code);
}

/// Colors and guest output are escape sequences and UTF-8, which a Windows console only draws when
/// told to. It is left as it was.
#[cfg(windows)]
mod console {
    use std::sync::LazyLock;

    use windows_sys::{
        Win32::System::Console::{
            CONSOLE_MODE, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            GetConsoleMode, GetConsoleOutputCP, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
            STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode, SetConsoleOutputCP,
        },
        core::BOOL,
    };

    const UTF_8: u32 = 65001;
    const SCREENS: [STD_HANDLE; 2] = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    /// The modes of the screens that are consoles, and the code page, as the CLI found them.
    static ORIGINAL: LazyLock<([Option<CONSOLE_MODE>; 2], u32)> = LazyLock::new(|| {
        let modes = SCREENS.map(|stream| {
            let mut mode = 0;
            // SAFETY: a stream that is no console only makes the call fail; `mode` is writable.
            (unsafe { GetConsoleMode(GetStdHandle(stream), &mut mode) } != 0).then_some(mode)
        });
        // SAFETY: the call takes no pointer.
        (modes, unsafe { GetConsoleOutputCP() })
    });

    pub(super) fn prepare() {
        let (modes, _) = *ORIGINAL;
        if modes == [None, None] {
            return;
        }
        // SAFETY: none of these calls takes a pointer, and the handler is a plain function.
        unsafe {
            // For the commands that Ctrl-C and the like end at once.
            SetConsoleCtrlHandler(Some(ended), 1);
            SetConsoleOutputCP(UTF_8);
            for (stream, mode) in SCREENS.into_iter().zip(modes) {
                if let Some(mode) = mode {
                    let drawn = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
                    SetConsoleMode(GetStdHandle(stream), mode | drawn);
                }
            }
        }
    }

    pub(super) fn restore() {
        let (modes, code_page) = *ORIGINAL;
        if modes == [None, None] {
            return;
        }
        // SAFETY: none of these calls takes a pointer.
        unsafe {
            for (stream, mode) in SCREENS.into_iter().zip(modes) {
                if let Some(mode) = mode {
                    SetConsoleMode(GetStdHandle(stream), mode);
                }
            }
            SetConsoleOutputCP(code_page);
        }
    }

    unsafe extern "system" fn ended(_event: u32) -> BOOL {
        restore();
        // The next handler ends the process.
        0
    }
}
