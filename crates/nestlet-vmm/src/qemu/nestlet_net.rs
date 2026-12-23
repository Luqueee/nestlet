//! User-mode NAT through `nestlet-net` (`helpers/net`), one process per machine.
//!
//! It takes the place of `passt` where passt does not run; on Linux only tests ask for it. The
//! guest has the same address and gateway as with passt, and its resolver is the gateway.

use crate::diagnostics::Diagnostics;
use crate::sys::output_pipe;
use crate::{ManagedChild, NetworkConfig, ProcessRedirect};
use std::io::{self, PipeWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use super::passt::{GATEWAY, GUEST};

const READY_TIMEOUT: Duration = Duration::from_secs(5);

/// A running nestlet-net; killed and reaped when dropped, on every exit path of a machine.
#[derive(Debug)]
pub(super) struct NestletNet {
    pub(super) child: ManagedChild,
    /// The Unix socket QEMU connects to.
    pub(super) socket: PathBuf,
    /// Read until the end: Go ends a program that writes to a closed standard error.
    stderr: Diagnostics,
    /// nestlet-net ends when this closes, also when the host is killed.
    stdin: PipeWriter,
}

impl NestletNet {
    /// Start `executable` for the machine of instance directory `dir` and wait until it listens
    /// for QEMU and on every forward.
    pub(super) fn start(
        executable: &Path,
        dir: &Path,
        network: &NetworkConfig,
        owner: Option<&std::sync::Arc<crate::ProcessOwner>>,
    ) -> io::Result<Self> {
        if network.host_loopback {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nestlet-net never lets a guest reach the loopback of the host",
            ));
        }
        let socket = dir.join("net.sock");
        // A start that failed before QEMU connected leaves it.
        let _ = std::fs::remove_file(&socket);
        let forwards: Vec<_> = network
            .forwards
            .iter()
            .map(|forward| serde_json::json!({ "host": forward.host, "guest": forward.guest.port() }))
            .collect();
        let config = serde_json::json!({
            "guest": format!("{GUEST}/24"),
            "gateway": GATEWAY,
            "forwards": forwards,
            "qemu_socket": socket,
        });
        let (stdin, host) = io::pipe()?;
        let (mut ready, stdout) = output_pipe()?;
        let (output, stderr) = output_pipe()?;
        let output = Diagnostics::start(output)?;
        let child = crate::spawner::spawn_configured(
            owner,
            Command::new(executable),
            ProcessRedirect::Fd(stdin.into()),
            ProcessRedirect::Fd(stdout),
            ProcessRedirect::Fd(stderr),
            &[],
            false,
        )?;
        let mut helper = Self {
            child,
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
