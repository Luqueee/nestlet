//! The macOS guest: a control stream over a virtio socket to the host and guest-root
//! processes. No workspace root, proxy environment, foreground I/O, statistics or DNS.

#[cfg(not(target_arch = "aarch64"))]
compile_error!("the macOS agent supports Apple silicon guests only");

pub(crate) mod process;
mod vsock;

pub(crate) use vsock::open_port;

pub(crate) fn platform() -> nestlet_protocol::v3::Platform {
    use nestlet_protocol::v3::{Arch, Os, Platform};
    Platform {
        os: Os::Macos as i32,
        arch: Arch::Arm64 as i32,
    }
}

/// Only what is implemented: guest-root execution needs no capability value.
pub(crate) fn capabilities() -> Vec<i32> {
    Vec::new()
}
