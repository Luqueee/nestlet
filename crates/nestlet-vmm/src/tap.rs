//! Per-machine TAP devices on an existing Linux bridge.
//!
//! The device is not persistent: it exists while its file descriptor stays open, so it
//! disappears with the last descriptor and a crash leaves nothing behind. The host never
//! creates bridges and never touches addresses or uplinks.

use std::io;
use std::os::fd::OwnedFd;

/// An open TAP device already enslaved to its bridge and up.
#[derive(Debug)]
pub struct Tap {
    name: String,
    fd: OwnedFd,
}

/// Creates a [`Tap`] on the named bridge; replaceable so tests need no privileges.
pub type TapSource = fn(&str) -> io::Result<Tap>;

impl Tap {
    /// Interface name, `nst` followed by eight hex digits.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn fd(&self) -> &OwnedFd {
        &self.fd
    }

    /// Wraps a descriptor that is not a real TAP, for tests of the callers.
    pub fn from_parts(name: String, fd: OwnedFd) -> Self {
        Self { name, fd }
    }
}

/// A TAP the host could not create or attach: the host's setup, not an internal fault. Callers
/// tell it from other I/O errors with [`is_attach_error`], never by its text.
#[derive(Debug)]
struct AttachError(String);

impl std::fmt::Display for AttachError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cannot attach the network: {}", self.0)
    }
}

impl std::error::Error for AttachError {}

/// An I/O error of `kind` saying the network cannot be attached because of `reason`.
pub fn attach_error(kind: io::ErrorKind, reason: impl Into<String>) -> io::Error {
    io::Error::new(kind, AttachError(reason.into()))
}

/// Whether `error` was made by [`attach_error`].
pub fn is_attach_error(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<AttachError>())
}

fn cannot(step: &str, error: io::Error) -> io::Error {
    let reason = match error.raw_os_error() {
        Some(libc::EPERM | libc::EACCES) => format!("{step}: permission denied (CAP_NET_ADMIN)"),
        Some(libc::ENODEV) => format!("{step}: no such interface"),
        _ => format!("{step}: {error}"),
    };
    attach_error(error.kind(), reason)
}

/// Opens a TAP, enslaves it to `bridge` and brings it up. Failure closes the descriptor, which
/// removes the device again.
#[cfg(target_os = "linux")]
pub fn create(bridge: &str) -> io::Result<Tap> {
    use std::ffi::CString;
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};

    const TUNSETIFF: u64 = 0x4004_54ca;
    const SIOCBRADDIF: u64 = 0x89a2;
    const IFF_TAP: libc::c_short = 0x0002;
    const IFF_NO_PI: libc::c_short = 0x1000;

    fn name_of(name: &str) -> io::Result<[libc::c_char; libc::IFNAMSIZ]> {
        let mut out = [0 as libc::c_char; libc::IFNAMSIZ];
        if name.len() >= libc::IFNAMSIZ || name.bytes().any(|b| b == 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid interface name",
            ));
        }
        for (slot, byte) in out.iter_mut().zip(name.bytes()) {
            *slot = byte as libc::c_char;
        }
        Ok(out)
    }

    let bridge_name = name_of(bridge).map_err(|e| cannot("bridge name", e))?;
    let tun = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")
        .map_err(|e| cannot("open /dev/net/tun", e))?;
    let mut suffix = [0u8; 4];
    let mut name = String::new();
    // A random suffix collides with a live device only by chance; retry then.
    for _ in 0..4 {
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut suffix))
            .map_err(|e| cannot("random name", e))?;
        name = format!(
            "nst{:08x}",
            suffix.iter().fold(0u32, |all, b| all << 8 | u32::from(*b))
        );
        let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
        request.ifr_name = name_of(&name).expect("short ASCII name");
        request.ifr_ifru.ifru_flags = IFF_TAP | IFF_NO_PI;
        // SAFETY: `request` is a valid ifreq for the whole call.
        let done = unsafe { libc::ioctl(tun.as_raw_fd(), TUNSETIFF as _, &mut request) };
        match done {
            0 => break,
            _ => {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::EBUSY) {
                    return Err(cannot("create the TAP", error));
                }
                name.clear();
            }
        }
    }
    if name.is_empty() {
        return Err(cannot(
            "create the TAP",
            io::Error::other("no free interface name"),
        ));
    }
    // From here the descriptor is owned: any error closes it and the device goes away.
    let tap = Tap {
        name,
        fd: tun.into(),
    };
    let tap_name = name_of(&tap.name).expect("short ASCII name");
    let socket = {
        // SAFETY: plain socket(2); the result is checked before it is owned.
        let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
        if raw < 0 {
            return Err(cannot("open a control socket", io::Error::last_os_error()));
        }
        // SAFETY: `raw` is a fresh descriptor nobody else owns.
        unsafe { OwnedFd::from_raw_fd(raw) }
    };
    let c_tap = CString::new(tap.name.as_str()).expect("no NUL");
    // SAFETY: `c_tap` is NUL terminated.
    let index = unsafe { libc::if_nametoindex(c_tap.as_ptr()) };
    if index == 0 {
        return Err(cannot("find the TAP", io::Error::last_os_error()));
    }
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    request.ifr_name = bridge_name;
    request.ifr_ifru.ifru_ifindex = index as libc::c_int;
    // SAFETY: `request` is a valid ifreq for the whole call.
    if unsafe { libc::ioctl(socket.as_raw_fd(), SIOCBRADDIF as _, &mut request) } != 0 {
        let error = io::Error::last_os_error();
        return Err(cannot(&format!("attach to bridge {bridge}"), error));
    }
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    request.ifr_name = tap_name;
    // SAFETY: as above.
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFFLAGS as _, &mut request) } != 0 {
        return Err(cannot("read flags", io::Error::last_os_error()));
    }
    // SAFETY: SIOCGIFFLAGS filled the flags member.
    unsafe { request.ifr_ifru.ifru_flags |= libc::IFF_UP as libc::c_short };
    // SAFETY: as above.
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS as _, &mut request) } != 0 {
        return Err(cannot("bring up", io::Error::last_os_error()));
    }
    Ok(tap)
}

#[cfg(not(target_os = "linux"))]
pub fn create(_: &str) -> io::Result<Tap> {
    Err(attach_error(
        io::ErrorKind::Unsupported,
        "TAP devices need Linux",
    ))
}
