#[cfg(target_os = "linux")]
pub(crate) mod linux;
// Also built for tests on any host: the code is POSIX and its tests run on Linux.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "the entry point is only wired up on macOS")
)]
pub(crate) mod macos;
