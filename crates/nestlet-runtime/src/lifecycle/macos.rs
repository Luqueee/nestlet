//! Starting a macOS guest from an image bundle's memory state.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use nestlet_protocol::{link, v3};

use super::{StartError, Workspace};
use crate::macos_bundle::{Bundle, BundleError};
use crate::{
    Backend, Boot, DiskAttach, DiskFormat, DiskRole, MachineResources, MachineSpec, Platform,
    Resources, RestoreBoot, UefiBoot, readiness, serial_link,
};

/// Inputs for [`Workspace::start_macos`].
#[derive(Debug)]
pub struct MacosConfig {
    /// Backend that declares `macos/x86_64`, for example `QemuBackend::with_macos`.
    pub backend: Arc<dyn Backend>,
    /// Directory holding `manifest.json` and the bundle files.
    pub bundle: PathBuf,
    /// First line of `qemu --version` of the installed QEMU; must match the bundle's.
    pub qemu_version: String,
    /// Deadline for preparation, readiness and control negotiation, each.
    pub startup_timeout: Duration,
    /// Deadline for process termination and each cleanup attempt.
    pub shutdown_timeout: Duration,
}

fn failure(cause: String) -> StartError {
    StartError {
        cause,
        cleanup: None,
        pending: None,
        preparation: None,
    }
}

impl From<BundleError> for StartError {
    fn from(error: BundleError) -> Self {
        failure(error.to_string())
    }
}

impl Workspace {
    /// Restore the bundle's memory state into a private overlay, open a control session over the
    /// serial link and set the guest clock from the host's.
    ///
    /// Bundle contents are checked for paths, types and sizes only; run
    /// `Bundle::verify_hashes` when the bundle is installed. A bundle without a memory state is
    /// rejected: an unattended cold boot is not supported. The returned workspace has control
    /// enabled. The memory state is restored from the bundle, so disk writes the guest made
    /// after the save do not exist and the saved guest process state is exactly as saved.
    pub fn start_macos(config: MacosConfig) -> Result<Self, StartError> {
        let capabilities = config.backend.capabilities();
        if !capabilities.platforms.contains(&Platform::MACOS_X86_64) {
            return Err(failure(format!(
                "backend {} does not support platform {}",
                config.backend.name(),
                Platform::MACOS_X86_64
            )));
        }
        let bundle = Bundle::open(&config.bundle)?;
        bundle.check_qemu_version(&config.qemu_version)?;
        let manifest = bundle.manifest();
        let (Some(state), Some(golden)) = (&manifest.memory_state, &manifest.golden_overlay) else {
            return Err(failure(
                "the bundle has no memory state; unattended cold boot is not supported".into(),
            ));
        };
        let resources = Resources::prepare(
            config.backend.disks(),
            &bundle.path(golden),
            config.startup_timeout,
        )
        .map_err(|error| StartError {
            cause: format!("preparation: {error}"),
            cleanup: None,
            pending: None,
            preparation: Some(Box::new(error)),
        })?;
        let directory = resources.directory().to_owned();
        let mut workspace = Self {
            machine: None,
            machine_stopped: false,
            control: None,
            guest_control: None,
            resources: Some(resources),
            cleanup: None,
            conversion: None,
            backend: config.backend,
            directory,
            timeout: config.shutdown_timeout,
            cleaned: false,
            endpoints: Vec::new(),
            proxy: None,
            platform: Platform::MACOS_X86_64,
            initialize_dns: None,
        };
        // Firmware variables are saved in the state too, but QEMU still needs a writable file.
        let vars = workspace.directory.join("VARS.fd");
        if let Err(error) = fs::copy(bundle.path(&manifest.firmware_vars), &vars) {
            return Err(workspace.failed(format!("copy firmware variables: {error}")));
        }
        let resources = workspace.resources.as_ref().unwrap();
        let root = resources.overlay_path();
        let (code, loader, state) = (
            bundle.path(&manifest.firmware_code),
            bundle.path(&manifest.loader_disk),
            bundle.path(state),
        );
        let disks = [DiskAttach {
            path: &root,
            role: DiskRole::Root,
            format: DiskFormat::Qcow2,
            read_only: false,
        }];
        let spec = MachineSpec {
            platform: Platform::MACOS_X86_64,
            resources: MachineResources {
                cpus: manifest.vcpus,
                memory_mib: manifest.memory_mib,
            },
            boot: Boot::Restore(RestoreBoot {
                uefi: UefiBoot {
                    machine: &manifest.machine,
                    cpu_model: &manifest.cpu_model,
                    smc_osk: &manifest.smc_osk,
                    firmware_code: &code,
                    firmware_vars: &vars,
                    loader_disk: &loader,
                },
                state: &state,
            }),
            disks: &disks,
            network: None,
        };
        workspace.machine = match workspace.backend.launch(&spec, &resources.socket_path()) {
            Ok(machine) => Some(machine),
            Err(error) => {
                let cause = format!("launch {}: {error}", workspace.backend.name());
                return Err(workspace.failed(cause));
            }
        };
        let ready = readiness::wait(
            workspace.resources.as_ref().unwrap().listener().unwrap(),
            workspace.machine.as_deref_mut().unwrap(),
            config.startup_timeout,
            workspace.backend.name(),
            |device| serial_link::bridge(device, link::Config::default()),
        );
        match ready {
            Ok(control) => workspace.control = Some(control),
            Err(error) => return Err(workspace.failed(format!("readiness: {error}"))),
        }
        if let Err(error) = workspace.enable_control(config.startup_timeout) {
            return Err(workspace.failed(format!("enable guest control: {error}")));
        }
        if let Err(error) = workspace.set_guest_clock() {
            return Err(workspace.failed(format!("set guest clock: {error}")));
        }
        Ok(workspace)
    }

    /// A restored guest resumes at the clock it had when saved; correct it before any command.
    fn set_guest_clock(&self) -> io::Result<()> {
        let session = self.foreground_session()?;
        if !session.supports(v3::Capability::SetClock) {
            return Err(io::Error::other("the guest agent cannot set the clock"));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?;
        let channel = session.channel.clone();
        session.runtime.block_on(async move {
            v3::control_client::ControlClient::new(channel)
                .set_clock(v3::SetClockRequest {
                    unix_seconds: now.as_secs() as i64,
                    nanos: now.subsec_nanos(),
                })
                .await
                .map(|_| ())
                .map_err(|status| io::Error::other(status.to_string()))
        })
    }
}
