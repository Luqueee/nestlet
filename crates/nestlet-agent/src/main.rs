mod platform;
mod process;
mod service;

/// `agent poweroff`, run as a guest-root process by the host's graceful stop of a guest
/// that has no init system: flush every filesystem, then power the machine off.
#[cfg(target_os = "linux")]
fn power_off() -> ! {
    // SAFETY: both calls take no pointers; reboot needs root and does not return on success.
    unsafe {
        libc::sync();
        libc::reboot(libc::LINUX_REBOOT_CMD_POWER_OFF);
    }
    eprintln!(
        "nestlet agent: power off: {}",
        std::io::Error::last_os_error()
    );
    std::process::exit(1);
}

/// `agent sync`, run as a guest-root process by the host before it copies a disk: flush every
/// filesystem, so that the copy holds what the guest has written.
#[cfg(target_os = "linux")]
fn sync_all() -> ! {
    // SAFETY: sync takes no arguments and cannot fail.
    unsafe { libc::sync() };
    std::process::exit(0);
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("poweroff") {
        power_off();
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("sync") {
        sync_all();
    }
    if let Err(error) = service::run().await {
        eprintln!("nestlet agent: {error}");
        std::process::exit(1);
    }
}
