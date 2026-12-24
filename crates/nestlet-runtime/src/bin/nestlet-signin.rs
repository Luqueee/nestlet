//! What Windows runs at sign-in: it starts the installed host as `nestlet daemon start` does, and
//! ends. A program of the window subsystem, so that signing in opens no console window.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    // Nothing shows what this prints: the cause of a failure is what `daemon status` reads.
    let started = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| runtime.block_on(nestlet_runtime::start_at_signin()));
    if started.is_err() {
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("nestlet-signin: only for Windows, where it starts the host at sign-in");
    std::process::exit(1);
}
