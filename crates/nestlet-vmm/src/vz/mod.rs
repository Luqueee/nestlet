//! Virtualization.framework backend: a Linux aarch64 or macOS aarch64 guest on a
//! macOS aarch64 host, run by the signed `nestlet-vz-helper` process (one per machine).
//!
//! The helper's interface is flags only (see `argv`). The machine is that child
//! process: its exit is the machine's exit and killing it stops the VM. The helper also
//! ends when its standard input closes, so a machine never outlives a killed host. Disks
//! are raw copy-on-write clones made with `clonefile(2)`.

mod argv;
mod disks;
mod macos;
#[cfg(test)]
mod tests;

use std::io::{self, PipeWriter};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::Duration;

use crate::diagnostics::Diagnostics;
use crate::nestlet_net::{GATEWAY, Link, NestletNet};
use crate::sys::{self, LocalStream};
use crate::{
    Backend, BootKind, Capabilities, DiskFormat, DiskStore, ImageError, Machine, MachineSpec,
    ManagedChild, Platform, ProcessRedirect, UserNetwork,
};

/// Backend that starts one `nestlet-vz-helper` process per machine.
#[derive(Debug)]
pub struct VzBackend {
    helper: PathBuf,
    /// `nestlet-net`, which serves user-mode networking; without it the backend offers none.
    nestlet_net: Option<PathBuf>,
    cloner: disks::Cloner,
    guest: Guest,
}

#[derive(Debug)]
enum Guest {
    Linux,
    MacOs { bundle: PathBuf },
}

/// Virtio socket port the macOS guest agent connects to on the host.
pub const CONTROL_VSOCK_PORT: u32 = 1024;

impl VzBackend {
    /// `helper` is the helper executable. Disks are cloned with `clonefile(2)`, so
    /// the base and the instance directory must share an APFS volume.
    pub fn new(helper: PathBuf) -> Self {
        Self {
            helper,
            nestlet_net: None,
            cloner: disks::clonefile,
            guest: Guest::Linux,
        }
    }

    /// A backend for macOS guests booted from the bundle in `bundle`, which
    /// [`crate::macos_bundle::verify`] checks before each start.
    pub fn macos(helper: PathBuf, bundle: PathBuf) -> Self {
        Self {
            guest: Guest::MacOs { bundle },
            ..Self::new(helper)
        }
    }

    /// Offer Linux guests user-mode networking, served by the `nestlet-net` at `executable`.
    pub fn with_nestlet_net(mut self, executable: PathBuf) -> Self {
        self.nestlet_net = Some(executable);
        self
    }

    /// A backend whose clones are made by `cloner`, so disk behaviour can be tested
    /// where `clonefile(2)` does not exist.
    #[cfg(test)]
    fn with_cloner(helper: PathBuf, cloner: disks::Cloner) -> Self {
        Self {
            cloner,
            ..Self::new(helper)
        }
    }
}

impl Backend for VzBackend {
    fn name(&self) -> &str {
        "vz"
    }

    fn capabilities(&self) -> Capabilities<'_> {
        match self.guest {
            Guest::Linux => Capabilities {
                bridge_network: false,
                platforms: &[Platform::LINUX_AARCH64],
                boots: &[BootKind::Direct],
                console: Some("hvc0"),
                user_network: self.nestlet_net.as_ref().map(|_| UserNetwork {
                    dns: GATEWAY,
                    host_forwards: true,
                }),
            },
            Guest::MacOs { .. } => Capabilities {
                bridge_network: false,
                platforms: &[Platform::MACOS_AARCH64],
                boots: &[BootKind::MacOs],
                console: None,
                user_network: None,
            },
        }
    }

    fn disks(&self) -> &dyn DiskStore {
        self
    }

    fn macos_bundle(&self) -> Option<&Path> {
        match &self.guest {
            Guest::Linux => None,
            Guest::MacOs { bundle } => Some(bundle),
        }
    }

    /// Clone the bundle's disk and auxiliary storage into `directory`. Cloning that is not
    /// possible fails with the clone call's error, never falls back to a copy, never
    /// replaces an existing file, and leaves no partial file behind.
    fn prepare_macos_instance(
        &self,
        bundle: &crate::macos_bundle::Bundle,
        directory: &Path,
    ) -> Result<crate::MacOsInstance, ImageError> {
        self.prepare_macos(bundle, directory)
    }

    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        control_socket: &Path,
        _timeout: Duration,
    ) -> io::Result<Box<dyn Machine>> {
        self.start(spec, Control::Socket(control_socket))
    }

    fn launch_connected(
        &self,
        spec: &MachineSpec<'_>,
        _instance_dir: &Path,
        control: LocalStream,
        _timeout: Duration,
    ) -> io::Result<Box<dyn Machine>> {
        self.start(spec, Control::Connected(control))
    }
}

/// How the helper reaches the host's end of the control channel.
enum Control<'a> {
    Socket(&'a Path),
    Connected(LocalStream),
}

impl VzBackend {
    fn start(&self, spec: &MachineSpec<'_>, control: Control<'_>) -> io::Result<Box<dyn Machine>> {
        if !spec.filesystems.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backend vz does not support directory mounts (virtio-fs)",
            ));
        }
        let kind = spec.boot.kind();
        if !self.capabilities().boots.contains(&kind) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("backend vz does not support {kind} for this guest"),
            ));
        }
        let (network, card) = match spec.network {
            None => (None, None),
            Some(network) => {
                let executable = self.nestlet_net.as_deref().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "backend vz does not support user networking without nestlet-net",
                    )
                })?;
                let (card, end) = sys::frame_pair()?;
                let helper = NestletNet::start(executable, Link::Datagram(end), network, None)?;
                (Some(helper), Some(card))
            }
        };
        let args = argv::helper_args(spec, &control, card.as_ref().map(AsRawFd::as_raw_fd))?;
        let mut command = Command::new(&self.helper);
        command.args(args);
        let mut inherit: Vec<_> = card.iter().map(AsRawFd::as_raw_fd).collect();
        if let Control::Connected(stream) = &control {
            inherit.push(stream.as_raw_fd());
        }
        sys::keep_open(&mut command, &inherit);
        let (stdin, host) = io::pipe()?;
        let (reader, writer) = sys::output_pipe()?;
        let stderr = Diagnostics::start(reader)?;
        // `card` and `control` are closed here once the helper has them.
        let child = crate::spawner::spawn_configured(
            None,
            command,
            ProcessRedirect::Fd(stdin.into()),
            ProcessRedirect::Null,
            ProcessRedirect::Fd(writer),
            &inherit,
            false,
        )
        .map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", self.helper.display()))
        })?;
        Ok(Box::new(VzMachine {
            child,
            network,
            stderr,
            _stdin: host,
        }))
    }
}

impl DiskStore for VzBackend {
    fn overlay_format(&self) -> DiskFormat {
        DiskFormat::Raw
    }

    fn create_overlay(
        &self,
        base: &Path,
        overlay: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        disks::create_overlay(self.cloner, base, overlay, timeout)
    }

    fn convert_overlay(
        &self,
        overlay: &Path,
        output: PathBuf,
        timeout: Duration,
    ) -> Result<(), ImageError> {
        disks::convert_overlay(self.cloner, overlay, output, timeout)
    }
}

#[derive(Debug)]
struct VzMachine {
    child: ManagedChild,
    /// Declared after `child`: it ends with the machine.
    network: Option<NestletNet>,
    stderr: Diagnostics,
    /// The helper ends when this closes, also when the host is killed.
    _stdin: PipeWriter,
}

impl Machine for VzMachine {
    fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    fn terminate(&mut self) -> io::Result<()> {
        let result = self.child.kill();
        self.network = None;
        result
    }
    fn diagnostics(&self, exited: bool) -> String {
        self.stderr.text(exited)
    }
    fn guest_network_failed(&self) -> bool {
        self.stderr.network_failed()
    }
}
