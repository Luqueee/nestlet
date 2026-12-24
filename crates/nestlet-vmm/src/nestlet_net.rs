//! User-mode NAT through `nestlet-net` (`helpers/net`), one process per machine.
//!
//! It takes the place of `passt` where passt does not run; on Linux only tests ask for it. The
//! guest has the same address and gateway as with passt, and its resolver is the gateway.

use crate::diagnostics::Diagnostics;
use crate::sys::{self, OwnedFd, output_pipe};
use crate::{ManagedChild, NetworkConfig, ProcessRedirect};
use std::io::{self, PipeWriter, Read, Write};
use std::net::Ipv4Addr;
use std::os::fd::AsRawFd;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

/// The address the guest gives itself, and the gateway of its network. passt serves the same.
pub(crate) const GUEST: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
pub(crate) const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

const READY_TIMEOUT: Duration = Duration::from_secs(5);

/// How the network card of the machine reaches nestlet-net.
pub(crate) enum Link {
    /// A Unix socket QEMU connects to.
    #[cfg(target_os = "linux")]
    QemuSocket(PathBuf),
    /// A connected datagram socket the helper inherits: one Ethernet frame per datagram.
    Datagram(OwnedFd),
}

/// A running nestlet-net; killed and reaped when dropped, on every exit path of a machine.
#[derive(Debug)]
pub(crate) struct NestletNet {
    pub(crate) child: ManagedChild,
    /// The Unix socket QEMU connects to.
    #[cfg(target_os = "linux")]
    pub(crate) socket: Option<PathBuf>,
    /// Read until the end: Go ends a program that writes to a closed standard error.
    stderr: Diagnostics,
    /// nestlet-net ends when this closes, also when the host is killed.
    stdin: PipeWriter,
}

impl NestletNet {
    /// Start `executable` on `link` and wait until it serves the machine and every forward.
    pub(crate) fn start(
        executable: &Path,
        link: Link,
        network: &NetworkConfig,
        owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
    ) -> io::Result<Self> {
        if network.host_loopback {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nestlet-net never lets a guest reach the loopback of the host",
            ));
        }
        let forwards: Vec<_> = network
            .forwards
            .iter()
            .map(|forward| serde_json::json!({ "host": forward.host, "guest": forward.guest.port() }))
            .collect();
        let mut config = serde_json::json!({
            "guest": format!("{GUEST}/24"),
            "gateway": GATEWAY,
            "forwards": forwards,
        });
        let mut command = Command::new(executable);
        let mut inherit = Vec::new();
        #[cfg(target_os = "linux")]
        let mut socket = None;
        match &link {
            #[cfg(target_os = "linux")]
            Link::QemuSocket(path) => {
                // A start that failed before QEMU connected leaves it.
                let _ = std::fs::remove_file(path);
                config["qemu_socket"] = serde_json::json!(path);
                socket = Some(path.clone());
            }
            Link::Datagram(end) => {
                config["datagram_fd"] = end.as_raw_fd().into();
                inherit.push(end.as_raw_fd());
                sys::keep_open(&mut command, &inherit);
            }
        }
        let (stdin, host) = io::pipe()?;
        let (mut ready, stdout) = output_pipe()?;
        let (output, stderr) = output_pipe()?;
        let output = Diagnostics::start(output)?;
        let child = crate::spawner::spawn_configured(
            owner,
            command,
            ProcessRedirect::Fd(stdin.into()),
            ProcessRedirect::Fd(stdout),
            ProcessRedirect::Fd(stderr),
            &inherit,
            false,
        )?;
        // Its end of the link is its own from here on.
        drop(link);
        let mut helper = Self {
            child,
            #[cfg(target_os = "linux")]
            socket,
            stderr: output,
            stdin: host,
        };
        // A process that already ended refuses it; the loop below says why it ended.
        let _ = writeln!(helper.stdin, "{config}");
        let started = Instant::now();
        loop {
            match ready.read(&mut [0; 16]) {
                Ok(count) if count > 0 => return Ok(helper),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
            if let Some(status) = helper.child.try_wait()? {
                return Err(io::Error::other(format!(
                    "nestlet-net ended before it served the guest network ({status}): {}",
                    helper.stderr.text(true)
                )));
            }
            if started.elapsed() > READY_TIMEOUT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "nestlet-net did not become ready in time",
                ));
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for NestletNet {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
