//! User-mode NAT through `passt`, one process per machine.
//!
//! The host starts passt on a Unix socket in the instance directory and QEMU connects to it
//! (`-netdev stream`, QEMU >= 7.2). The guest keeps the addresses of QEMU's old user network
//! (`10.0.2.15/24`, gateway `10.0.2.2`, resolver `10.0.2.3`); passt maps the resolver to the
//! host's. Mapping the gateway to the host's loopback is switched off: a guest reaches the
//! outside, not the services that listen only on the user's `localhost`.

use crate::ManagedChild;
use std::ffi::OsString;
use std::io::{self, Read};
use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::TcpForward;
use crate::diagnostics::Diagnostics;

/// The guest address the NIC configuration of the guest image expects.
pub const GUEST: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
pub const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
pub const RESOLVER: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 3);
const SOCKET: &str = "passt.sock";
/// passt writes its pid here once its forward ports are bound; the socket exists sooner.
const PID_FILE: &str = "passt.pid";
const READY_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(target_os = "linux")]
fn readiness_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut pipe = [-1; 2];
    if unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(pipe[0]), OwnedFd::from_raw_fd(pipe[1])) })
}

#[cfg(not(target_os = "linux"))]
fn readiness_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "connected passt requires Linux",
    ))
}

/// The socket and pid file of the passt of a machine whose instance directory is `dir`: in it, or,
/// when `shared` names a directory (a system host, see `with_passt_dir`), in `shared` under a name
/// of the instance directory's.
pub(super) fn files(dir: &Path, shared: Option<&Path>) -> (PathBuf, PathBuf) {
    match shared {
        Some(shared) => {
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            (
                shared.join(format!("{name}-{SOCKET}")),
                shared.join(format!("{name}-{PID_FILE}")),
            )
        }
        None => (dir.join(SOCKET), dir.join(PID_FILE)),
    }
}

/// The arguments for a passt serving `socket`, with `forwards` as the only way in. Both
/// supported passt generations (Debian 13's 2025-05 and current) accept exactly these.
fn arguments(
    socket: &Path,
    pid_file: &Path,
    forwards: &[TcpForward],
    host_loopback: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--foreground",
        "--quiet",
        // passt ends with the one client (QEMU) it serves.
        "--one-off",
        "--ipv4-only",
    ]
    .map(OsString::from)
    .into();
    if host_loopback {
        args.extend(["--map-host-loopback".into(), GATEWAY.to_string().into()]);
    } else {
        args.push("--no-map-gw".into());
    }
    args.push("--socket".into());
    args.push(socket.as_os_str().to_owned());
    args.extend(["--pid".into(), pid_file.as_os_str().to_owned()]);
    // Naming the resolver for DHCP makes passt stop looking for the host's, so name that too.
    if let Some(host) = host_resolver() {
        args.extend(["--dns-host".into(), host.to_string().into()]);
    }
    for (option, value) in [
        ("--address", GUEST.to_string()),
        ("--netmask", "24".to_owned()),
        ("--gateway", GATEWAY.to_string()),
        // Static guests are configured with the resolver; DHCP guests are told about it.
        ("--dns", RESOLVER.to_string()),
        ("--dns-forward", RESOLVER.to_string()),
        ("--udp-ports", "none".to_owned()),
    ] {
        args.extend([option.into(), value.into()]);
    }
    if forwards.is_empty() {
        args.extend(["--tcp-ports".into(), "none".into()]);
    }
    for forward in forwards {
        args.extend([
            "--tcp-ports".into(),
            format!(
                "{}/{}:{}",
                forward.host.ip(),
                forward.host.port(),
                forward.guest.port()
            )
            .into(),
        ]);
    }
    args
}

/// The first IPv4 nameserver of the host (a loopback stub such as systemd-resolved's included).
fn host_resolver() -> Option<Ipv4Addr> {
    std::fs::read_to_string("/etc/resolv.conf")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("nameserver")?.trim().parse().ok())
}

/// A running passt; killed and reaped when dropped, on every exit path of a machine.
#[derive(Debug)]
pub(super) struct Passt {
    pub(super) child: ManagedChild,
    stderr: Diagnostics,
    /// What it leaves behind outside the instance directory, removed with it.
    files: Option<[PathBuf; 2]>,
    pub(super) qemu_peer: Option<UnixStream>,
}

impl Passt {
    /// Start `executable` for the machine of instance directory `dir` and wait until its socket
    /// accepts QEMU.
    pub(super) fn start(
        executable: &Path,
        dir: &Path,
        shared: Option<&Path>,
        forwards: &[TcpForward],
        host_loopback: bool,
        owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
        connected: bool,
    ) -> io::Result<Self> {
        let (socket, pid_file) = files(dir, shared);
        if owner.is_some() && !connected {
            use std::os::unix::ffi::OsStrExt;
            if socket.as_os_str().as_bytes().len() >= 108 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("passt Unix socket path is too long: {}", socket.display()),
                ));
            }
        }
        let (qemu_peer, passt_peer, mut readiness, readiness_writer) = if connected {
            let (qemu_peer, mut passt_peer) = UnixStream::pair()?;
            let (reader, writer) = readiness_pipe()?;
            #[cfg(target_os = "linux")]
            if let Some((_, target)) = owner.and_then(|owner| owner.mapped_descriptor())
                && passt_peer.as_raw_fd() == target
            {
                passt_peer = passt_peer.try_clone()?;
            }
            (
                Some(qemu_peer),
                Some(passt_peer),
                Some(std::fs::File::from(reader)),
                Some(writer),
            )
        } else {
            let _ = std::fs::remove_file(&socket);
            let _ = std::fs::remove_file(&pid_file);
            (None, None, None, None)
        };
        let (reader, writer) = UnixStream::pair()?;
        let mut command = Command::new(executable);
        let mut args = arguments(&socket, &pid_file, forwards, host_loopback);
        let mut inherited = [-1; 1];
        let count = if let (Some(peer), Some(_)) = (&passt_peer, &readiness_writer) {
            let position = args
                .iter()
                .position(|arg| arg == "--socket")
                .expect("socket argument");
            args[position] = "--fd".into();
            args[position + 1] = peer.as_raw_fd().to_string().into();
            let position = args
                .iter()
                .position(|arg| arg == "--pid")
                .expect("pid argument");
            // passt closes all inherited FDs except stdio and --fd before opening its pidfile.
            args[position + 1] = "/proc/self/fd/1".into();
            inherited = [peer.as_raw_fd()];
            1
        } else {
            0
        };
        command.args(args);
        // SAFETY: descriptors remain open through spawn and fcntl is async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                for &fd in &inherited[..count] {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let stdout = match readiness_writer {
            Some(writer) => crate::ProcessRedirect::Fd(writer),
            None => crate::ProcessRedirect::Null,
        };
        let mut child = crate::spawner::spawn_configured(
            owner,
            command,
            crate::ProcessRedirect::Null,
            stdout,
            crate::ProcessRedirect::Fd(OwnedFd::from(writer)),
            &inherited[..count],
            false,
        )?;
        drop(passt_peer);
        let stderr = match Diagnostics::start(reader) {
            Ok(stderr) => stderr,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let mut passt = Self {
            child,
            stderr,
            files: if connected {
                None
            } else {
                shared.map(|_| [socket.clone(), pid_file.clone()])
            },
            qemu_peer,
        };
        let started = Instant::now();
        loop {
            if let Some(status) = passt.child.try_wait()? {
                // passt writes addresses as ip/port; name the requested forwards as callers do.
                let requested: Vec<_> = forwards
                    .iter()
                    .map(|forward| format!("{} -> guest {}", forward.host, forward.guest.port()))
                    .collect();
                return Err(io::Error::other(format!(
                    "passt ended before it served the guest network ({status}; forwards: {}): {}",
                    if requested.is_empty() {
                        "none".to_owned()
                    } else {
                        requested.join(", ")
                    },
                    passt.stderr.text(true)
                )));
            }
            // Connecting to probe would spend the one client `--one-off` serves.
            if let Some(readiness) = &mut readiness {
                let mut marker = [0; 32];
                match readiness.read(&mut marker) {
                    Ok(n) if n > 0 => return Ok(passt),
                    Ok(0) => {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "passt closed its readiness channel",
                        ));
                    }
                    Ok(_) => unreachable!(),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            } else if socket.exists()
                && std::fs::metadata(&pid_file).is_ok_and(|file| file.len() > 0)
            {
                return Ok(passt);
            }
            if started.elapsed() > READY_TIMEOUT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "passt did not become ready in time",
                ));
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Passt {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for file in self.files.iter().flatten() {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// The QEMU `-netdev` option that joins passt's socket.
pub(super) fn netdev_fd(fd: std::os::fd::RawFd) -> OsString {
    format!("stream,id=net0,server=off,addr.type=fd,addr.str={fd}").into()
}

pub(super) fn netdev(socket: &Path) -> OsString {
    let mut bytes = b"stream,id=net0,server=off,addr.type=unix,addr.path=".to_vec();
    for &byte in std::os::unix::ffi::OsStrExt::as_bytes(socket.as_os_str()) {
        bytes.push(byte);
        if byte == b',' {
            bytes.push(byte);
        }
    }
    OsString::from_vec(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires packaged passt; set NESTLET_TEST_ENGINE_DIR"]
    fn real_passt_accepts_a_connected_socket_and_exits_with_its_peer() {
        let engine = PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
        let dir = super::super::tempfile_dir::Dir::new();
        let mut process = Passt::start(
            &engine.join("bin/passt"),
            dir.path(),
            None,
            &[],
            false,
            None,
            true,
        )
        .unwrap();
        assert!(!dir.path().join(SOCKET).exists());
        assert!(!dir.path().join(PID_FILE).exists());
        drop(process.qemu_peer.take());
        let deadline = Instant::now() + READY_TIMEOUT;
        while process.child.try_wait().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "passt did not exit after its peer closed"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn without_forwards_nothing_is_forwarded_and_the_host_loopback_is_not_mapped() {
        let args: Vec<_> = arguments(
            Path::new("/run/m/passt.sock"),
            Path::new("/run/m/passt.pid"),
            &[],
            false,
        )
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
        let joined = args.join(" ");
        assert!(args.contains(&"--no-map-gw".to_owned()), "{joined}");
        assert!(!joined.contains("--map-host-loopback"), "{joined}");
        assert!(joined.contains("--socket /run/m/passt.sock"), "{joined}");
        assert!(joined.contains("--tcp-ports none"), "{joined}");
        assert!(joined.contains("--udp-ports none"), "{joined}");
        assert!(
            joined.contains("--address 10.0.2.15 --netmask 24"),
            "{joined}"
        );
        assert!(
            joined.contains("--dns 10.0.2.3 --dns-forward 10.0.2.3"),
            "{joined}"
        );
    }

    #[test]
    fn a_forward_binds_its_host_address_and_targets_the_guest_port() {
        let forward = TcpForward {
            host: "127.0.0.2:31234".parse().unwrap(),
            guest: "10.0.2.15:8080".parse().unwrap(),
        };
        let joined = arguments(Path::new("/s"), Path::new("/p"), &[forward], false)
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            joined.contains("--tcp-ports 127.0.0.2/31234:8080"),
            "{joined}"
        );
        assert!(!joined.contains("--tcp-ports none"), "{joined}");
    }

    #[test]
    fn only_an_explicit_request_maps_the_gateway_to_the_host_loopback() {
        let joined = arguments(Path::new("/s"), Path::new("/p"), &[], true)
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("--map-host-loopback 10.0.2.2"), "{joined}");
        assert!(!joined.contains("--no-map-gw"), "{joined}");
    }

    #[test]
    fn the_netdev_escapes_commas_of_the_socket_path() {
        let option = netdev(Path::new("/a,b/passt.sock"));
        assert_eq!(
            option,
            "stream,id=net0,server=off,addr.type=unix,addr.path=/a,,b/passt.sock"
        );
    }
}
