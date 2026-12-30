use std::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};
use std::thread;
use std::time::{Duration, Instant};

use crate::{
    Backend, Boot, BootKind, Capabilities, DirectBoot, DiskAttach, DiskFormat, DiskRole, MacOsBoot,
    Machine, MachineResources, MachineSpec, NetworkConfig, Platform, PreparationError, Resources,
    SystemDiskBoot, readiness,
};
use nestlet_vmm::{ManagedChild, macos_bundle, sys::LocalStream};

/// Caller-provided guest-visible proxy settings. Values may contain credentials.
#[derive(Clone, Default)]
pub struct ProxyConfig {
    /// Guest-reachable endpoint offered to HTTP clients.
    pub http: Option<String>,
    /// Guest-reachable endpoint offered to HTTPS clients.
    pub https: Option<String>,
    /// Bypass list interpreted by the guest application.
    pub no_proxy: Option<String>,
}

impl fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyConfig").finish_non_exhaustive()
    }
}

/// Explicit local inputs for an unstable internal workspace lifecycle.
#[derive(Debug)]
pub struct WorkspaceConfig {
    /// Selected virtual machine backend.
    pub backend: Arc<dyn Backend>,
    /// Guest operating system and architecture.
    pub platform: Platform,
    /// Guest CPU and memory allocation.
    pub resources: MachineResources,
    /// Linux kernel image.
    pub kernel: PathBuf,
    /// Controlled guest initramfs.
    pub initramfs: PathBuf,
    /// Firmware that starts the kernel; the backend's default when `None`.
    pub firmware: Option<PathBuf>,
    /// Read-only qcow2 backing image.
    pub base_image: PathBuf,
    /// Where the instance directory is created; the system temporary directory if `None`.
    /// Anything the workspace later hard-links elsewhere (an exported disk) needs the same
    /// file system as that destination, which the system temporary directory rarely is.
    pub run_root: Option<PathBuf>,
    /// None leaves the guest disconnected; Some attaches a user-mode network.
    pub network: Option<NetworkConfig>,
    /// Directory mounts served over virtio-fs by daemons the caller owns; they are devices of
    /// the machine, not disks. Empty is a workspace without any. A machine that has them does
    /// not restart from its retained disks, as the daemons belong to the running machine.
    pub filesystems: Vec<nestlet_vmm::FilesystemAttach>,
    /// Proxy settings offered only to processes that opt in.
    pub proxy: Option<ProxyConfig>,
    /// Deadline for each preparation and readiness stage.
    pub startup_timeout: Duration,
    /// Deadline for process termination and each cleanup attempt.
    pub shutdown_timeout: Duration,
}

/// Configuration of a macOS guest workspace (see [`Workspace::start_macos`]).
///
/// There is no kernel, base image, network or proxy: the guest boots from the sealed
/// bundle of `backend`, offline, and runs guest-root processes only.
pub struct MacOsWorkspaceConfig {
    /// A backend that runs macOS guests, such as `VzBackend::macos`.
    pub backend: Arc<dyn Backend>,
    /// Guest CPU and memory allocation. The framework refuses values below what the
    /// installed macOS needs and reports its reason.
    pub resources: MachineResources,
    /// Deadline for preparation and readiness; the bundle verification is not bounded by it.
    pub startup_timeout: Duration,
    /// Deadline for process termination and each cleanup attempt.
    pub shutdown_timeout: Duration,
}

/// Configuration of a full Linux server guest booted from its own system disk.
///
/// The guest runs its own kernel and init. Its disk must contain the Nestlet agent as a
/// service connected to the control port; a disk without it never becomes ready.
#[derive(Debug)]
pub struct SystemWorkspaceConfig {
    /// A backend that declares system disk boot, such as a firmware-configured QEMU.
    pub backend: Arc<dyn Backend>,
    /// Guest CPU and memory allocation.
    pub resources: MachineResources,
    /// Immutable bootable qcow2 disk. It is only read; the guest writes to a private overlay.
    pub system_disk: PathBuf,
    /// Directory that must contain the disk and every backing file.
    pub disk_root: PathBuf,
    /// Where the instance directory is created; the system temporary directory if `None`.
    /// A machine whose disk may be captured needs it on the same file system as `disk_root`.
    pub run_root: Option<PathBuf>,
    /// The frozen view `system_disk` is, when it is one. The machine keeps it alive.
    pub pin: Option<Arc<crate::FrozenDisk>>,
    /// Resume from a saved memory image instead of booting. `system_disk` must be the
    /// checkpoint's disk and the resources, network (none) and backend those it was taken with.
    pub restore: Option<crate::MemoryImage>,
    /// None leaves the guest disconnected.
    pub network: Option<NetworkConfig>,
    /// Raw data volume files, attached writable after the system disk in this order. The
    /// caller owns them and keeps them exclusively locked while the machine lives.
    pub volumes: Vec<PathBuf>,
    /// Directory mounts served over virtio-fs by daemons the caller owns; devices of the
    /// machine, not disks. Empty is the previous behavior. A restored machine needs the same
    /// list as the one saved, and a machine that has them does not restart from its disks.
    pub filesystems: Vec<nestlet_vmm::FilesystemAttach>,
    /// Deadline for preparation and readiness.
    pub startup_timeout: Duration,
    /// Deadline for process termination and each cleanup attempt.
    pub shutdown_timeout: Duration,
}

/// The command line of a Linux direct boot. `quiet` keeps informational kernel messages off the
/// boot console, which is slow to write; errors and panics still reach it.
fn boot_cmdline(console: &str) -> String {
    format!("console={console} quiet panic=-1")
}

/// Validate `network` against `capabilities` and return the resolver to initialize in the
/// guest, if any. Shared by every boot kind that can attach a NIC.
fn check_network(
    backend: &str,
    capabilities: &Capabilities<'_>,
    network: &NetworkConfig,
    wants_resolver: bool,
) -> Result<Option<Ipv4Addr>, StartError> {
    let invalid = |cause: String| StartError {
        cause,
        cleanup: None,
        pending: None,
        preparation: None,
        network_unavailable: false,
    };
    if let Some(bridge) = &network.bridge {
        if !capabilities.bridge_network {
            return Err(invalid(format!(
                "backend {backend} does not support bridge networking"
            )));
        }
        if !network.forwards.is_empty() {
            return Err(invalid(
                "bridge networking cannot be combined with host forwards".to_owned(),
            ));
        }
        if !crate::BridgeAttachment::is_valid_bridge_name(&bridge.bridge) {
            return Err(invalid(format!("invalid bridge name {:?}", bridge.bridge)));
        }
        if bridge.mac[0] & 1 != 0 {
            return Err(invalid("bridge MAC must be unicast".to_owned()));
        }
        return Ok(None);
    }
    let user_network = capabilities.user_network.ok_or_else(|| {
        invalid(format!(
            "backend {backend} does not support user networking"
        ))
    })?;
    if !network.forwards.is_empty() && !user_network.host_forwards {
        return Err(invalid(format!(
            "backend {backend} does not support host forwards"
        )));
    }
    for forward in &network.forwards {
        if !forward.host.ip().is_loopback() || forward.host.port() == 0 || forward.guest.port() == 0
        {
            return Err(invalid(format!(
                "invalid TCP forward {} -> {}: host must be IPv4 loopback and both ports must be nonzero",
                forward.host, forward.guest
            )));
        }
    }
    Ok(wants_resolver.then_some(user_network.dns))
}

/// A failed start, including any cleanup failure and retained owned state.
#[derive(Debug)]
pub struct StartError {
    /// The stage and original failure.
    pub cause: String,
    /// Failure to terminate or clean up after the original failure.
    pub cleanup: Option<String>,
    /// Retained instance for retrying cleanup when it did not complete.
    pub pending: Option<Box<Workspace>>,
    /// Preparation error, including any retained image helper.
    pub preparation: Option<Box<PreparationError>>,
    /// The failure was a TAP the host could not create or attach (the host's setup).
    pub network_unavailable: bool,
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.cause)?;
        if let Some(cleanup) = &self.cleanup {
            write!(f, "; cleanup failed: {cleanup}")?;
        }
        Ok(())
    }
}
impl std::error::Error for StartError {}

/// Owns one machine and its private resources; not a stable public API.
#[derive(Debug)]
pub struct Workspace {
    machine: Option<Box<dyn Machine>>,
    machine_stopped: bool,
    control: Option<LocalStream>,
    guest_control: Option<crate::control::GuestControl>,
    resources: Option<Resources>,
    cleanup: Option<Receiver<(Resources, io::Result<()>)>>,
    conversion: Option<ManagedChild>,
    backend: Arc<dyn Backend>,
    directory: PathBuf,
    timeout: Duration,
    cleaned: bool,
    endpoints: Vec<SocketAddrV4>,
    proxy: Option<ProxyConfig>,
    platform: Platform,
    initialize_dns: Option<Ipv4Addr>,
    /// How to boot the same disks again; `None` for a guest that cannot restart.
    plan: Option<Plan>,
}

/// What a cold boot of an existing instance needs besides its retained disks.
#[derive(Debug, Clone)]
struct Plan {
    resources: MachineResources,
    boot: PlanBoot,
    volumes: Vec<PathBuf>,
    /// The NIC every boot attaches, with the same MAC and a TAP of its own.
    network: Option<NetworkConfig>,
}

#[derive(Debug, Clone)]
enum PlanBoot {
    Direct {
        kernel: PathBuf,
        initramfs: PathBuf,
        firmware: Option<PathBuf>,
        cmdline: String,
    },
    System,
}

impl Workspace {
    /// Prepare resources, launch the machine and wait for the guest readiness service.
    ///
    /// Success requires the exact `NESTLET_READY_V1\n` message while the owned
    /// child is alive. It does not imply that applications or networking are ready.
    /// `startup_timeout` applies separately to image creation and readiness;
    /// image-helper termination may take an additional second. Failed preparation
    /// may also wait up to `startup_timeout` for its cleanup. Failed launch or
    /// readiness invokes [`Self::stop`] with its own per-stage shutdown deadlines,
    /// so the total start duration is not bounded by a single timeout.
    ///
    /// On failure, [`StartError::cause`] retains the original error and
    /// [`StartError::cleanup`] reports any additional lifecycle cleanup failure.
    /// If [`StartError::pending`] is present, call [`Self::stop`] on that workspace
    /// to retry; if [`StartError::preparation`] is present, use
    /// [`PreparationError::retry_cleanup`] to retry pending preparation cleanup.
    /// Dropping either error or workspace is not a guarantee of cleanup.
    pub fn start(config: WorkspaceConfig) -> Result<Self, StartError> {
        Self::start_inner(config, None, None)
    }

    /// Start with a second, private writable qcow2 overlay backed by `workspace_base`.
    ///
    /// The base must be a trusted existing qcow2 image, remain unchanged and accessible
    /// until this workspace is stopped, and contain a filesystem the guest can
    /// mount. The guest is responsible for mounting it; this does not prepare an
    /// OCI image or select a process root. Its backing chain is not validated
    /// and may reference external files; this is not a security boundary.
    /// No image command is executed.
    /// The base is never removed by workspace cleanup. Each image creation has
    /// its own startup deadline and uses the existing preparation error contract.
    pub fn start_with_workspace_disk(
        config: WorkspaceConfig,
        workspace_base: &Path,
    ) -> Result<Self, StartError> {
        Self::start_inner(config, Some(workspace_base), None)
    }

    pub(crate) fn start_inner(
        config: WorkspaceConfig,
        workspace_base: Option<&Path>,
        input_disk: Option<&Path>,
    ) -> Result<Self, StartError> {
        let capabilities = config.backend.capabilities();
        let invalid = |cause: String| StartError {
            cause,
            cleanup: None,
            pending: None,
            preparation: None,
            network_unavailable: false,
        };
        if !capabilities.platforms.contains(&config.platform) {
            return Err(invalid(format!(
                "backend {} does not support platform {}",
                config.backend.name(),
                config.platform
            )));
        }
        let boot_kind = config.platform.boot_kind();
        if !capabilities.boots.contains(&boot_kind) {
            return Err(invalid(format!(
                "backend {} does not support {boot_kind}",
                config.backend.name()
            )));
        }
        if boot_kind == BootKind::MacOs {
            let name = config.backend.name();
            if config.network.is_some() && capabilities.user_network.is_none() {
                return Err(invalid(format!(
                    "backend {name} does not support user networking"
                )));
            }
            if workspace_base.is_some() || input_disk.is_some() {
                return Err(invalid(format!(
                    "backend {name} does not support workspace disks or OCI images for {} guests",
                    config.platform
                )));
            }
            return Err(invalid(format!(
                "backend {name} starts {} guests only through Workspace::start_macos",
                config.platform
            )));
        }
        let console = capabilities.console.ok_or_else(|| {
            invalid(format!(
                "backend {} declares no console for {boot_kind}",
                config.backend.name()
            ))
        })?;
        let cmdline = boot_cmdline(console);
        config.resources.validate().map_err(|error| {
            invalid(format!(
                "invalid machine resources for backend {}: {error}",
                config.backend.name()
            ))
        })?;
        let mut resolver = None;
        if let Some(network) = &config.network {
            resolver = check_network(
                config.backend.name(),
                &capabilities,
                network,
                workspace_base.is_some() && input_disk.is_none(),
            )?;
        }
        let resources = Resources::prepare_with_workspace(
            config.backend.disks(),
            &config.base_image,
            workspace_base,
            input_disk.is_some(),
            config.run_root.as_deref(),
            config.startup_timeout,
        )
        .map_err(|error| StartError {
            cause: format!("preparation: {error}"),
            cleanup: None,
            pending: None,
            preparation: Some(Box::new(error)),
            network_unavailable: false,
        })?;
        let directory = resources.directory().to_owned();
        let workspace = Self {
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
            proxy: config.proxy,
            platform: config.platform,
            initialize_dns: resolver,
            // A user-mode NAT is plain data (forwards) and a new passt each boot; a bridge
            // holds a TAP that belongs to one VM.
            plan: (config.network.as_ref().is_none_or(|n| n.bridge.is_none())
                && input_disk.is_none()
                && config.filesystems.is_empty())
            .then(|| Plan {
                resources: config.resources,
                boot: PlanBoot::Direct {
                    kernel: config.kernel.clone(),
                    initramfs: config.initramfs.clone(),
                    firmware: config.firmware.clone(),
                    cmdline: cmdline.clone(),
                },
                volumes: Vec::new(),
                network: config.network.clone(),
            }),
        };
        let resources = workspace.resources.as_ref().unwrap();
        let root = resources.overlay_path();
        let format = workspace.backend.disks().overlay_format();
        let data = resources.workspace_overlay().map(Path::to_owned);
        let mut disks =
            Vec::with_capacity(1 + usize::from(data.is_some()) + usize::from(input_disk.is_some()));
        disks.push(DiskAttach {
            path: &root,
            role: DiskRole::Root,
            format,
            read_only: false,
        });
        if let Some(path) = &data {
            disks.push(DiskAttach {
                path,
                role: DiskRole::Workspace,
                format,
                read_only: false,
            });
        }
        if let Some(path) = input_disk {
            disks.push(DiskAttach {
                path,
                role: DiskRole::Input,
                format: DiskFormat::Raw,
                read_only: true,
            });
        }
        let spec = MachineSpec {
            platform: config.platform,
            resources: config.resources,
            boot: Boot::Direct(DirectBoot {
                kernel: &config.kernel,
                initramfs: &config.initramfs,
                firmware: config.firmware.as_deref(),
                cmdline: &cmdline,
            }),
            disks: &disks,
            network: config.network.as_ref(),
            filesystems: &config.filesystems,
            restore: false,
        };
        workspace.launch_and_wait(&spec, config.startup_timeout, config.network.as_ref())
    }

    /// Take over the instance directory of a machine a previous host kept with [`Self::keep`].
    /// It comes up stopped, with the plan an image machine of `config` would have, and
    /// [`Self::restart`] boots it.
    pub(crate) fn adopt_stopped(
        config: WorkspaceConfig,
        instance_directory: &Path,
    ) -> io::Result<Self> {
        let capabilities = config.backend.capabilities();
        let console = capabilities.console.ok_or_else(|| {
            io::Error::other(format!(
                "backend {} declares no console",
                config.backend.name()
            ))
        })?;
        config
            .resources
            .validate()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
        let resolver = match &config.network {
            Some(network) => check_network(config.backend.name(), &capabilities, network, true)
                .map_err(|error| io::Error::other(error.cause))?,
            None => None,
        };
        let resources = Resources::adopt(
            instance_directory,
            config.backend.disks().overlay_format().extension(),
        )?;
        let directory = resources.directory().to_owned();
        Ok(Self {
            machine: None,
            machine_stopped: true,
            control: None,
            guest_control: None,
            resources: Some(resources),
            cleanup: None,
            conversion: None,
            backend: config.backend,
            directory,
            timeout: config.shutdown_timeout,
            cleaned: false,
            endpoints: config
                .network
                .iter()
                .flat_map(|network| network.forwards.iter().map(|rule| rule.host))
                .collect(),
            proxy: config.proxy,
            platform: config.platform,
            initialize_dns: resolver,
            plan: Some(Plan {
                resources: config.resources,
                boot: PlanBoot::Direct {
                    kernel: config.kernel,
                    initramfs: config.initramfs,
                    firmware: config.firmware,
                    cmdline: boot_cmdline(console),
                },
                volumes: Vec::new(),
                network: config.network,
            }),
        })
    }

    /// Release a gracefully stopped machine without removing its instance directory, which
    /// the caller keeps and a later [`Self::adopt_stopped`] takes over.
    pub(crate) fn keep(&mut self) -> io::Result<()> {
        if !self.machine_stopped || self.cleaned {
            return Err(io::Error::other("only a stopped machine can be kept"));
        }
        self.stop_child()?;
        if let Some(mut resources) = self.resources.take() {
            resources.retain_directory();
        }
        self.cleaned = true;
        Ok(())
    }

    /// Launch the machine, wait for the readiness message and record the forwarded endpoints.
    /// Any failure stops and cleans up the instance.
    fn launch_and_wait(
        mut self,
        spec: &MachineSpec<'_>,
        startup_timeout: Duration,
        network: Option<&NetworkConfig>,
    ) -> Result<Self, StartError> {
        let resources = self.resources.as_ref().unwrap();
        let socket = resources.socket_path();
        let (host_control, child_control) = match resources.control_pair() {
            Ok(Some((host, child))) => (Some(host), Some(child)),
            Ok(None) => (None, None),
            Err(error) => return Err(self.failed(format!("create control channel: {error}"))),
        };
        let launched = if let Some(child) = child_control {
            self.backend
                .launch_connected(spec, resources.directory(), child, startup_timeout)
        } else {
            self.backend.launch(spec, &socket, startup_timeout)
        };
        self.machine = Some(match launched {
            Ok(machine) => machine,
            Err(error) => {
                let cause = format!("launch {}: {error}", self.backend.name());
                let mut failure = self.failed(cause);
                failure.network_unavailable = nestlet_vmm::tap::is_attach_error(&error);
                return Err(failure);
            }
        });
        let result = if let Some(control) = host_control {
            readiness::wait_connected(
                control,
                self.machine.as_deref_mut().unwrap(),
                startup_timeout,
                self.backend.name(),
            )
        } else {
            readiness::wait(
                self.resources.as_ref().unwrap().listener().unwrap(),
                self.machine.as_deref_mut().unwrap(),
                startup_timeout,
                self.backend.name(),
            )
        };
        match result {
            Ok(control) => self.control = Some(control),
            Err(error) => {
                let context = network.map_or_else(String::new, |network| {
                    format!(
                        "; {} network forwards: {:?}",
                        self.backend.name(),
                        network.forwards
                    )
                });
                return Err(self.failed(format!("readiness: {error}{context}")));
            }
        }
        if let Some(network) = network {
            self.endpoints = network.forwards.iter().map(|rule| rule.host).collect();
        }
        Ok(self)
    }

    /// Start a macOS guest from the sealed bundle of `config.backend` and wait for the
    /// guest readiness service.
    ///
    /// The bundle's manifest and every digest are verified first (a pass over the whole
    /// disk; the time is not bounded by `startup_timeout`) and a failed check creates no
    /// resource. The instance then gets its own clones of the disk and auxiliary storage
    /// and its own machine identifier; the bundle is only read. Success means the Darwin
    /// agent reached the readiness message, as in [`Self::start`]; call
    /// [`Self::enable_control`] next. A macOS guest has no network, workspace disk or OCI
    /// image, so none can be requested. The guest runs only guest-root processes.
    pub fn start_macos(config: MacOsWorkspaceConfig) -> Result<Self, StartError> {
        let capabilities = config.backend.capabilities();
        let invalid = |cause: String| StartError {
            cause,
            cleanup: None,
            pending: None,
            preparation: None,
            network_unavailable: false,
        };
        let name = config.backend.name();
        if !capabilities.platforms.contains(&Platform::MACOS_AARCH64) {
            return Err(invalid(format!(
                "backend {name} does not support platform {}",
                Platform::MACOS_AARCH64
            )));
        }
        if !capabilities.boots.contains(&BootKind::MacOs) {
            return Err(invalid(format!(
                "backend {name} does not support {}",
                BootKind::MacOs
            )));
        }
        let bundle_directory = config
            .backend
            .macos_bundle()
            .ok_or_else(|| invalid(format!("backend {name} has no macOS bundle")))?
            .to_owned();
        config.resources.validate().map_err(|error| {
            invalid(format!(
                "invalid machine resources for backend {name}: {error}"
            ))
        })?;
        let bundle = macos_bundle::verify(&bundle_directory)
            .map_err(|error| invalid(format!("verify macOS bundle: {error}")))?;
        let resources =
            Resources::prepare_macos(config.backend.as_ref(), &bundle, config.startup_timeout)
                .map_err(|error| StartError {
                    cause: format!("preparation: {error}"),
                    cleanup: None,
                    pending: None,
                    preparation: Some(Box::new(error)),
                    network_unavailable: false,
                })?;
        let directory = resources.directory().to_owned();
        let instance = resources
            .macos_instance()
            .cloned()
            .expect("macOS preparation records its instance");
        let workspace = Self {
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
            platform: Platform::MACOS_AARCH64,
            initialize_dns: None,
            plan: None,
        };
        let hardware_model = bundle.hardware_model();
        let disks = [DiskAttach {
            path: &instance.disk,
            role: DiskRole::Root,
            format: DiskFormat::Raw,
            read_only: false,
        }];
        let spec = MachineSpec {
            platform: Platform::MACOS_AARCH64,
            resources: config.resources,
            boot: Boot::MacOs(MacOsBoot {
                hardware_model: &hardware_model,
                auxiliary_storage: &instance.auxiliary_storage,
                machine_identifier: &instance.machine_identifier,
            }),
            disks: &disks,
            network: None,
            filesystems: &[],
            restore: false,
        };
        workspace.launch_and_wait(&spec, config.startup_timeout, None)
    }

    /// Start a Linux server guest from its own bootable system disk and wait for the
    /// agent service the disk runs to reach the readiness message.
    ///
    /// The disk and its backing chain are verified first (local qcow2, inside
    /// `config.disk_root`, bounded depth) and a failed check creates no resource. The
    /// instance gets a private overlay and firmware variable store; the disk is only
    /// read. Readiness means the agent connected, not that services or SSH are up.
    pub fn start_system(config: SystemWorkspaceConfig) -> Result<Self, StartError> {
        let capabilities = config.backend.capabilities();
        let name = config.backend.name();
        let invalid = |cause: String| StartError {
            cause,
            cleanup: None,
            pending: None,
            preparation: None,
            network_unavailable: false,
        };
        if !capabilities.platforms.contains(&Platform::LINUX_X86_64) {
            return Err(invalid(format!(
                "backend {name} does not support platform {}",
                Platform::LINUX_X86_64
            )));
        }
        if !capabilities.boots.contains(&BootKind::SystemDisk)
            || config.backend.firmware().is_none()
        {
            return Err(invalid(format!(
                "backend {name} does not support {}",
                BootKind::SystemDisk
            )));
        }
        config.resources.validate().map_err(|error| {
            invalid(format!(
                "invalid machine resources for backend {name}: {error}"
            ))
        })?;
        let resolver = match &config.network {
            Some(network) => check_network(name, &capabilities, network, false)?,
            None => None,
        };
        debug_assert!(resolver.is_none());
        let disk = config
            .backend
            .verify_system_disk(
                &config.system_disk,
                &config.disk_root,
                config.startup_timeout,
            )
            .map_err(|error| invalid(format!("{}: {}", error.stage, error.source)))?;
        let resources = Resources::prepare_system(
            config.backend.as_ref(),
            &disk,
            config.run_root.as_deref(),
            config.startup_timeout,
        )
        .map_err(|error| StartError {
            cause: format!("preparation: {error}"),
            cleanup: None,
            pending: None,
            preparation: Some(Box::new(error)),
            network_unavailable: false,
        })?;
        let mut resources = resources;
        if let Some(frozen) = config.pin.clone() {
            resources.hold(frozen);
        }
        let directory = resources.directory().to_owned();
        let overlay = resources.overlay_path();
        let vars = resources
            .firmware_vars()
            .expect("system preparation records its variable store")
            .to_owned();
        let code = config
            .backend
            .firmware()
            .expect("checked above")
            .code
            .clone();
        let format = config.backend.disks().overlay_format();
        let workspace = Self {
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
            platform: Platform::LINUX_X86_64,
            initialize_dns: None,
            // A volume belongs to the running machine, not to the retained disks; a NIC is
            // attached again by every boot.
            plan: (config.volumes.is_empty() && config.filesystems.is_empty()).then(|| Plan {
                resources: config.resources,
                boot: PlanBoot::System,
                volumes: Vec::new(),
                network: config.network.clone(),
            }),
        };
        let mut disks = vec![DiskAttach {
            path: &overlay,
            role: DiskRole::Root,
            format,
            read_only: false,
        }];
        disks.extend(config.volumes.iter().map(|path| DiskAttach {
            path,
            role: DiskRole::Volume,
            format: DiskFormat::Raw,
            read_only: false,
        }));
        let spec = MachineSpec {
            platform: Platform::LINUX_X86_64,
            resources: config.resources,
            boot: Boot::SystemDisk(SystemDiskBoot {
                code: &code,
                vars: &vars,
            }),
            disks: &disks,
            network: config.network.as_ref(),
            filesystems: &config.filesystems,
            restore: config.restore.is_some(),
        };
        match &config.restore {
            Some(image) => workspace.launch_restored(&spec, image, config.startup_timeout),
            None => {
                workspace.launch_and_wait(&spec, config.startup_timeout, config.network.as_ref())
            }
        }
    }

    /// Launch paused, load `image` and resume, then wait for the agent to announce a new
    /// control session.
    fn launch_restored(
        mut self,
        spec: &MachineSpec<'_>,
        image: &crate::MemoryImage,
        timeout: Duration,
    ) -> Result<Self, StartError> {
        // The pflash store is outside the memory image: put back the checkpoint's copy.
        let vars = self
            .resources
            .as_ref()
            .and_then(Resources::firmware_vars)
            .expect("system preparation records its variable store")
            .to_owned();
        if let Err(error) = self
            .resources
            .as_ref()
            .unwrap()
            .restore_firmware(&image.vars, &vars)
        {
            let cause = format!(
                "restore firmware variables from {}: {error}",
                image.vars.display()
            );
            return Err(self.failed(cause));
        }
        let resources = self.resources.as_ref().unwrap();
        let socket = resources.socket_path();
        let (host_control, child_control) = match resources.control_pair() {
            Ok(Some((host, child))) => (Some(host), Some(child)),
            Ok(None) => (None, None),
            Err(error) => return Err(self.failed(format!("create control channel: {error}"))),
        };
        let launched = if let Some(child) = child_control {
            self.backend
                .launch_connected(spec, resources.directory(), child, timeout)
        } else {
            self.backend.launch(spec, &socket, timeout)
        };
        self.machine = Some(match launched {
            Ok(machine) => machine,
            Err(error) => {
                let cause = format!("launch {}: {error}", self.backend.name());
                let mut failure = self.failed(cause);
                failure.network_unavailable = nestlet_vmm::tap::is_attach_error(&error);
                return Err(failure);
            }
        });
        let backend = self.backend.name().to_owned();
        let machine = self.machine.as_deref_mut().unwrap();
        let result = (|| {
            let mut control = if let Some(control) = host_control {
                readiness::resync_connected(control, machine, timeout, &backend)?
            } else {
                readiness::accept_resync(
                    self.resources.as_ref().unwrap().listener().unwrap(),
                    machine,
                    timeout,
                    &backend,
                )?
            };
            machine.load_memory(&image.memory, timeout)?;
            machine.resume(timeout)?;
            readiness::wait_ready_after_resync(&mut control, machine, timeout, &backend)?;
            Ok::<_, io::Error>(control)
        })();
        match result {
            Ok(control) => {
                self.control = Some(control);
                Ok(self)
            }
            Err(error) => Err(self.failed(format!("restore: {error}"))),
        }
    }

    /// Save this running system machine's disk and memory at one paused instant under
    /// `directory` (created private) and keep it running. The guest should be quiesced
    /// first by the caller. The disk view is linked inside `root` as for
    /// [`Self::capture_disk`]; the returned files are secrets.
    pub fn checkpoint(
        &mut self,
        root: &Path,
        directory: &Path,
        timeout: Duration,
    ) -> io::Result<crate::Checkpoint> {
        if !self.backend.memory_checkpoint() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("backend {} has no memory checkpoints", self.backend.name()),
            ));
        }
        // Checked before pausing: a snapshot the agent cannot resume would only fail at restore.
        if !self
            .foreground_session()?
            .supports(nestlet_protocol::v3::Capability::ResumableSession)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the guest agent cannot resume a restored session; rebuild the system disk with a current agent",
            ));
        }
        let machine = self
            .machine
            .as_mut()
            .ok_or_else(|| io::Error::other("the machine is not running"))?;
        let resources = self
            .resources
            .as_ref()
            .expect("running machine has resources");
        resources.create_private_dir(directory)?;
        if let Err(error) = machine.pause(timeout) {
            let _ = resources.remove_private(directory, true);
            return Err(error);
        }
        let outcome = self.checkpoint_paused(root, directory, timeout);
        let resumed = self
            .machine
            .as_mut()
            .expect("checked above")
            .resume(timeout);
        match (outcome, resumed) {
            (Ok(checkpoint), Ok(())) => Ok(checkpoint),
            (Err(error), _) => {
                let _ = self
                    .resources
                    .as_ref()
                    .unwrap()
                    .remove_private(directory, true);
                Err(error)
            }
            (Ok(_), Err(error)) => {
                let _ = self
                    .resources
                    .as_ref()
                    .unwrap()
                    .remove_private(directory, true);
                Err(io::Error::other(format!(
                    "the checkpoint was taken but the machine did not resume: {error}"
                )))
            }
        }
    }

    fn checkpoint_paused(
        &mut self,
        root: &Path,
        directory: &Path,
        timeout: Duration,
    ) -> io::Result<crate::Checkpoint> {
        let view = self.capture_disk(root, timeout)?;
        let vars_source = self
            .resources
            .as_ref()
            .and_then(Resources::firmware_vars)
            .ok_or_else(|| io::Error::other("only a system disk workspace can be checkpointed"))?
            .to_owned();
        let vars = directory.join("vars.fd");
        let memory = directory.join("memory.img");
        let resources = self
            .resources
            .as_ref()
            .expect("checkpoint retains resources");
        drop(resources.create_private_file(&vars)?);
        drop(resources.create_private_file(&memory)?);
        resources.restore_firmware(&vars_source, &vars)?;
        self.machine
            .as_mut()
            .expect("checked by the caller")
            .save_memory(&memory, timeout)?;
        Ok(crate::Checkpoint { view, memory, vars })
    }

    /// Copy the private writable overlay of the running machine's workspace disk to `to`
    /// (which must not exist) while its CPUs are paused, so that the copy is one instant of
    /// the disk. The copy still names the shared image disk as its backing file, which must
    /// stay in place. The guest should have synced first; without that the copy is only as
    /// complete as what the guest had written out.
    pub fn copy_workspace_disk(&mut self, to: &Path, timeout: Duration) -> io::Result<()> {
        let overlay = self
            .resources
            .as_ref()
            .and_then(Resources::workspace_overlay)
            .ok_or_else(|| io::Error::other("the machine has no workspace disk"))?
            .to_owned();
        let machine = self
            .machine
            .as_mut()
            .ok_or_else(|| io::Error::other("the machine is not running"))?;
        machine.pause(timeout)?;
        let copied = self.resources.as_ref().unwrap().copy_new_file(&overlay, to);
        let resumed = self
            .machine
            .as_mut()
            .expect("checked above")
            .resume(timeout);
        match (copied, resumed) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), _) => {
                let _ = self.resources.as_ref().unwrap().remove_private(to, false);
                Err(error)
            }
            (Ok(()), Err(error)) => {
                let _ = self.resources.as_ref().unwrap().remove_private(to, false);
                Err(io::Error::other(format!(
                    "the disk was copied but the machine did not resume: {error}"
                )))
            }
        }
    }

    /// Freeze the running system machine's disk as an immutable view and keep the machine
    /// running on a new overlay. The view is a hard link inside `root`, so it needs to be on
    /// the machine's file system, and it lives as long as the returned handle or this machine
    /// uses it. Quiescing the guest first is the caller's job; without it the view is only
    /// crash-consistent.
    pub fn capture_disk(
        &mut self,
        root: &Path,
        timeout: Duration,
    ) -> io::Result<Arc<crate::FrozenDisk>> {
        if !self.backend.live_disk_capture() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "backend {} cannot capture a running disk",
                    self.backend.name()
                ),
            ));
        }
        let resources = self
            .resources
            .as_mut()
            .filter(|resources| resources.firmware_vars().is_some())
            .ok_or_else(|| io::Error::other("only a system disk workspace can be captured"))?;
        let machine = self
            .machine
            .as_mut()
            .ok_or_else(|| io::Error::other("the machine is not running"))?;
        #[cfg(target_os = "linux")]
        let frozen = if let Some(storage) = resources.storage() {
            crate::FrozenDisk::link_owned(
                storage,
                root,
                &resources.current_top(),
                resources.last_pin(),
            )?
        } else {
            crate::FrozenDisk::link(root, &resources.current_top(), resources.last_pin())?
        };
        #[cfg(not(target_os = "linux"))]
        let frozen = crate::FrozenDisk::link(root, &resources.current_top(), resources.last_pin())?;
        let new_top = frozen.top_path();
        self.backend
            .disks()
            .create_overlay(frozen.path(), new_top.clone(), timeout)
            .map_err(|error| {
                let kind = match error.source.kind() {
                    io::ErrorKind::Unsupported => io::ErrorKind::Unsupported,
                    _ => io::ErrorKind::Other,
                };
                io::Error::new(kind, format!("{}: {}", error.stage, error.source))
            })?;
        if let Err(error) = machine.capture_disk(&new_top, timeout) {
            let _ = resources.remove_private(&new_top, false);
            return Err(error);
        }
        resources.pin(new_top, frozen.clone());
        Ok(frozen)
    }

    /// After a graceful shutdown, keep the machine's final disk as an immutable view in
    /// `root` that new machines can start from. The machine must be stopped afterwards as
    /// usual; the view outlives it for as long as the returned handle does.
    pub fn freeze_stopped_disk(&mut self, root: &Path) -> io::Result<Arc<crate::FrozenDisk>> {
        if self.is_running()? {
            return Err(io::Error::other("the machine is still running"));
        }
        let resources = self
            .resources
            .as_ref()
            .filter(|resources| resources.firmware_vars().is_some())
            .ok_or_else(|| io::Error::other("only a system disk workspace has a disk to freeze"))?;
        #[cfg(target_os = "linux")]
        if let Some(storage) = resources.storage() {
            return crate::FrozenDisk::link_owned(
                storage,
                root,
                &resources.current_top(),
                resources.last_pin(),
            );
        }
        crate::FrozenDisk::link(root, &resources.current_top(), resources.last_pin())
    }

    /// Whether [`Self::restart`] can boot this instance's retained disks again.
    pub fn can_restart(&self) -> bool {
        self.plan.is_some() && !self.cleaned && self.cleanup.is_none()
    }

    /// Cold-boot the retained disks of a gracefully stopped machine and wait for guest
    /// control, within `timeout`. Memory and processes do not survive; the disk does.
    ///
    /// On failure the new VM is terminated again and the disks stay retained, so the call
    /// may be repeated; an error from that termination is reported in the message and
    /// [`Self::is_running`] then tells whether a VM is left.
    pub fn restart(&mut self, timeout: Duration) -> io::Result<()> {
        let plan = match &self.plan {
            Some(plan) if self.can_restart() && self.machine_stopped => plan.clone(),
            _ => {
                return Err(io::Error::other(
                    "only a gracefully stopped machine can restart",
                ));
            }
        };
        if let Some(worker) = self.guest_control.as_mut() {
            worker.stop(self.timeout)?;
            if !worker.is_finished() {
                return Err(io::Error::other("the old control worker did not finish"));
            }
            self.guest_control = None;
        }
        let resources = self
            .resources
            .as_ref()
            .ok_or_else(|| io::Error::other("resources are gone"))?;
        let top = resources.current_top();
        let data = resources.workspace_overlay().map(Path::to_owned);
        let vars = resources.firmware_vars().map(Path::to_owned);
        let socket = resources.socket_path();
        let format = self.backend.disks().overlay_format();
        let mut disks = vec![DiskAttach {
            path: &top,
            role: DiskRole::Root,
            format,
            read_only: false,
        }];
        if let Some(path) = &data {
            disks.push(DiskAttach {
                path,
                role: DiskRole::Workspace,
                format,
                read_only: false,
            });
        }
        disks.extend(plan.volumes.iter().map(|path| DiskAttach {
            path,
            role: DiskRole::Volume,
            format: DiskFormat::Raw,
            read_only: false,
        }));
        let code = self
            .backend
            .firmware()
            .map(|firmware| firmware.code.clone());
        let boot = match &plan.boot {
            PlanBoot::Direct {
                kernel,
                initramfs,
                firmware,
                cmdline,
            } => Boot::Direct(DirectBoot {
                kernel,
                initramfs,
                firmware: firmware.as_deref(),
                cmdline,
            }),
            PlanBoot::System => Boot::SystemDisk(SystemDiskBoot {
                code: code
                    .as_deref()
                    .ok_or_else(|| io::Error::other("the backend lost its firmware"))?,
                vars: vars
                    .as_deref()
                    .ok_or_else(|| io::Error::other("the firmware variables are gone"))?,
            }),
        };
        let spec = MachineSpec {
            platform: self.platform,
            resources: plan.resources,
            boot,
            disks: &disks,
            network: plan.network.as_ref(),
            // A plan exists only for a machine without directory mounts.
            filesystems: &[],
            restore: false,
        };
        // The old machine object is dropped first so that it cannot remove the new one's files.
        self.machine = None;
        let resources = self.resources.as_ref().expect("restart retains resources");
        let (host_control, child_control) = match resources.control_pair()? {
            Some((host, child)) => (Some(host), Some(child)),
            None => (None, None),
        };
        let launched = if let Some(child) = child_control {
            self.backend
                .launch_connected(&spec, resources.directory(), child, timeout)
        } else {
            self.backend.launch(&spec, &socket, timeout)
        };
        self.machine = Some(launched.map_err(|error| {
            io::Error::other(format!("launch {}: {error}", self.backend.name()))
        })?);
        self.machine_stopped = false;
        let ready = if let Some(control) = host_control {
            readiness::wait_connected(
                control,
                self.machine.as_deref_mut().expect("just launched"),
                timeout,
                self.backend.name(),
            )
        } else {
            readiness::wait(
                self.resources
                    .as_ref()
                    .and_then(Resources::listener)
                    .ok_or_else(|| io::Error::other("the readiness listener is gone"))?,
                self.machine.as_deref_mut().expect("just launched"),
                timeout,
                self.backend.name(),
            )
        };
        let outcome = match ready {
            Ok(control) => {
                self.control = Some(control);
                self.enable_control(timeout)
            }
            Err(error) => Err(io::Error::other(format!("readiness: {error}"))),
        };
        if let Err(error) = outcome {
            return Err(match self.stop_child() {
                Ok(()) => error,
                Err(cleanup) => io::Error::other(format!("{error}; terminate failed: {cleanup}")),
            });
        }
        Ok(())
    }

    /// Ask the guest's init to power off and wait for the VM process to exit on its own.
    ///
    /// Requires enabled control. Nothing is killed: if the guest has not powered off within
    /// `timeout` this fails with `TimedOut` and the machine keeps running, so a disk is
    /// never taken from a force-stopped guest. On success the VM has exited; call
    /// [`Self::stop`] to release the instance.
    pub fn shutdown_graceful(&mut self, timeout: Duration) -> io::Result<()> {
        let control = self
            .guest_control
            .as_ref()
            .ok_or_else(|| io::Error::other("guest control is not enabled"))?;
        // A guest that powers off at once drops the connection before it answers: the start is
        // then uncertain, and only whether the VM exits tells.
        let process = crate::process::start_with_proxy(
            control,
            crate::process::ProcessRequest {
                // A system disk runs its own init; the controlled guest has only the agent.
                // `plan` cannot tell them apart: a machine that cannot restart has none.
                argv: if self
                    .resources
                    .as_ref()
                    .and_then(Resources::firmware_vars)
                    .is_some()
                {
                    vec!["/bin/systemctl".into(), "poweroff".into()]
                } else {
                    vec!["/agent".into(), "poweroff".into()]
                },
                cwd: "/".into(),
                env: Vec::new(),
                use_proxy: false,
            },
            None,
            crate::process::LogMode::Callbacks {
                stdout: Box::new(|_| Ok(())),
                stderr: Box::new(|_| Ok(())),
            },
            timeout,
        );
        let machine = self
            .machine
            .as_mut()
            .filter(|_| !self.machine_stopped)
            .ok_or_else(|| io::Error::other("machine is not running"))?;
        let started = Instant::now();
        loop {
            if machine.exited()?.is_some() {
                break;
            }
            if started.elapsed() >= timeout {
                return Err(match process {
                    Err(error) => error,
                    Ok(_) => io::Error::new(
                        io::ErrorKind::TimedOut,
                        "the guest did not power off in time; it was not force-stopped",
                    ),
                });
            }
            thread::sleep(Duration::from_millis(20));
        }
        drop(process);
        self.machine_stopped = true;
        self.control.take();
        Ok(())
    }
    /// Power the guest off, verify its overlay and publish it in `store` as generation `id`
    /// on top of `parent`, then release the instance.
    ///
    /// Only a graceful shutdown is accepted (see [`Self::shutdown_graceful`]); on any
    /// failure nothing is published, the staged file is removed and, unless the guest is
    /// still running after a timeout, the instance is stopped. The caller must have started
    /// this workspace from `parent`'s disk (for example through `store.lease(parent)`).
    pub fn seal(
        &mut self,
        store: &crate::SystemDiskStore,
        id: &str,
        parent: &str,
        timeout: Duration,
    ) -> io::Result<crate::DiskManifest> {
        let overlay = match &self.resources {
            Some(resources) if resources.firmware_vars().is_some() && resources.captured() => {
                return Err(io::Error::other(
                    "a machine whose disk was captured for a fork cannot be sealed",
                ));
            }
            Some(resources) if resources.firmware_vars().is_some() => resources.overlay_path(),
            _ => {
                return Err(io::Error::other(
                    "only a system disk workspace can be sealed",
                ));
            }
        };
        self.shutdown_graceful(timeout)?;
        let sealed = store.adopt(self.backend.as_ref(), &overlay, id, parent, timeout);
        let stopped = self.stop();
        let manifest = sealed?;
        stopped?;
        Ok(manifest)
    }

    fn failed(mut self, mut cause: String) -> StartError {
        let cleanup = self.stop();
        if let Some(machine) = &self.machine {
            let text = machine.diagnostics(self.machine_stopped);
            if !text.is_empty() {
                cause.push_str(&format!("; {} stderr: {text}", self.backend.name()));
            }
        }
        let (cleanup, pending) = match cleanup {
            Ok(()) => (None, None),
            Err(error) => (Some(error.to_string()), Some(Box::new(self))),
        };
        StartError {
            cause,
            cleanup,
            pending,
            preparation: None,
            network_unavailable: false,
        }
    }

    /// Switch the ready channel to versioned guest control within one deadline.
    ///
    /// The transition is attempted only once; repeated calls return an error,
    /// regardless of whether the channel is still connected. Reconnection is
    /// not supported. This call blocks for at most `timeout` waiting for
    /// negotiation and uses an owned worker, including when invoked from an
    /// asynchronous runtime. On timeout
    /// it requests cancellation; `stop` waits for worker shutdown separately.
    /// For a networked workspace disk, initializes DNS once before allowing any
    /// process. Existing resolver files and symlinks are preserved; later changes
    /// are not repaired. The controlled guest must not have other actors moving
    /// the workspace root or its ancestors during initialization.
    /// Success does not itself start an application or imply its readiness.
    pub fn enable_control(&mut self, timeout: Duration) -> io::Result<()> {
        if self.guest_control.is_some() {
            return Err(io::Error::other("control transition already attempted"));
        }
        let stream = self
            .control
            .take()
            .ok_or_else(|| io::Error::other("control channel unavailable"))?;
        let mut worker =
            crate::control::GuestControl::spawn(stream, self.platform, self.initialize_dns)?;
        let result = worker.wait_ready(timeout);
        self.guest_control = Some(worker);
        result
    }

    /// Start an execution after control negotiation, without invoking a shell.
    ///
    /// `timeout` bounds acknowledgement, not the execution. On timeout the
    /// pending start RPC is cancelled and its outcome remains uncertain.
    /// Output sinks are installed before the request is sent. At most 32
    /// executions may be observed at once; a blocked callback retains its slot.
    pub fn spawn(
        &self,
        request: crate::process::ProcessRequest,
        logs: crate::process::LogMode,
        timeout: Duration,
    ) -> io::Result<crate::process::Process> {
        let control = self
            .guest_control
            .as_ref()
            .ok_or_else(|| io::Error::other("guest control is not enabled"))?;
        crate::process::start_with_proxy(control, request, self.proxy.as_ref(), logs, timeout)
    }

    /// Start an explicit process in the attached workspace disk using guest control.
    ///
    /// The image's environment, working directory and user are defaults. A
    /// timeout or lost observation leaves the start outcome uncertain.
    pub fn spawn_workspace(
        &self,
        request: crate::process::WorkspaceProcessRequest,
        logs: crate::process::LogMode,
        timeout: Duration,
    ) -> io::Result<crate::process::Process> {
        let control = self
            .guest_control
            .as_ref()
            .ok_or_else(|| io::Error::other("guest control is not enabled"))?;
        crate::process::start_workspace_with_proxy(
            control,
            request,
            self.proxy.as_ref(),
            logs,
            timeout,
        )
    }

    pub(crate) fn foreground_session(&self) -> io::Result<Arc<crate::control::GuestSession>> {
        self.guest_control
            .as_ref()
            .and_then(|control| control.connection.as_ref())
            .cloned()
            .ok_or_else(|| io::Error::other("guest control is not enabled"))
    }

    /// Configured listeners established by the backend at startup, in rule order.
    ///
    /// They are not an application readiness check and cease to be usable when
    /// the machine stops; they do not track a machine that subsequently exits.
    pub fn forwarded_endpoints(&self) -> &[SocketAddrV4] {
        &self.endpoints
    }

    /// Return the owned instance directory path for inspection or diagnostics.
    ///
    /// The path remains available after cleanup, but the directory no longer
    /// exists after a successful [`Self::stop`]. It may remain after a failure.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Observe whether the owned child is running, reaping it if it has exited.
    ///
    /// Returns `false` after the child exits or after successful stop; this does
    /// not itself remove instance resources. Returns an I/O error if checking or
    /// reaping the child fails.
    pub fn is_running(&mut self) -> io::Result<bool> {
        match self.machine.as_mut() {
            Some(machine) if !self.machine_stopped => {
                let alive = machine.exited()?.is_none();
                if !alive {
                    // The guest powered off or crashed by itself: the machine is stopped and
                    // its retained disks can boot again.
                    self.machine_stopped = true;
                    self.control.take();
                }
                Ok(alive)
            }
            _ => Ok(false),
        }
    }

    /// Forcibly terminate and reap the owned child, then remove owned resources.
    ///
    /// `shutdown_timeout` separately bounds control-worker shutdown, the wait
    /// for process termination and each wait for resource removal; it is not
    /// one combined deadline. A timed-out worker shutdown can be retried.
    /// If termination is not confirmed, resources are retained. A timed-out
    /// removal may still be running; a subsequent call waits for that same
    /// attempt. Returns an I/O error when termination, reaping or cleanup fails.
    /// Retry after an incomplete cleanup; repeated calls after confirmed cleanup
    /// succeed without acting on another process or instance.
    ///
    /// Dropping the workspace attempts cleanup only on a best-effort basis and
    /// cannot report success or guarantee removal. Use this method explicitly
    /// when the cleanup outcome matters.
    pub fn stop(&mut self) -> io::Result<()> {
        if self.cleaned {
            return Ok(());
        }
        self.stop_child()?;
        self.wait_conversion()?;
        if self.cleanup.is_none() {
            let mut resources = self.resources.take().expect("resources or cleanup worker");
            let (sender, receiver) = mpsc::channel();
            thread::spawn(move || {
                let result = resources.cleanup();
                let _ = sender.send((resources, result));
            });
            self.cleanup = Some(receiver);
        }
        match self.cleanup.as_ref().unwrap().recv_timeout(self.timeout) {
            Ok((resources, result)) => {
                self.cleanup = None;
                self.resources = Some(resources);
                result?;
                self.cleaned = true;
                Ok(())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "cleanup {} timed out; removal still in progress",
                    self.directory.display()
                ),
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::other(format!(
                "cleanup worker for {} disconnected",
                self.directory.display()
            ))),
        }
    }

    /// Stop the guest and export its separate workspace disk as a standalone
    /// qcow2 image, then clean owned VM resources.
    ///
    /// `destination` must not exist and must be on the same filesystem as the
    /// instance directory. The caller must exclusively control its parent.
    /// The guest must flush and unmount the filesystem before this call.
    /// The machine is reaped before conversion; the result has no backing image.
    /// On conversion or publication failure, owned resources are retained for
    /// retry. If cleanup fails after publication, the destination already
    /// exists: retry [`Self::stop`] rather than exporting again. A helper whose
    /// termination is unconfirmed retains the resources until it exits.
    pub fn finish_workspace_disk(&mut self, destination: &Path) -> io::Result<()> {
        if self.cleaned || self.cleanup.is_some() {
            return Err(io::Error::other(
                "workspace resources are no longer available",
            ));
        }
        self.stop_child()?;
        self.wait_conversion()?;
        let resources = self.resources.as_ref();
        let overlay = resources
            .and_then(Resources::workspace_overlay)
            .ok_or_else(|| io::Error::other("workspace has no separate disk"))?
            .to_owned();
        if resources.is_some_and(Resources::independent_workspace) {
            std::fs::hard_link(&overlay, destination)?;
            return self.stop();
        }
        let output = self.directory.join(format!(
            "standalone.{}",
            self.backend.disks().overlay_format().extension()
        ));
        match std::fs::remove_file(&output) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if let Err(crate::ImageError {
            stage,
            path,
            source,
            child,
            cleanup,
        }) = self
            .backend
            .disks()
            .convert_overlay(&overlay, output.clone(), self.timeout)
        {
            self.conversion = child;
            let detail =
                cleanup.map_or_else(String::new, |error| format!("; termination: {error}"));
            return Err(io::Error::new(
                source.kind(),
                format!("{stage} ({}): {source}{detail}", path.display()),
            ));
        }
        std::fs::hard_link(&output, destination)?;
        self.stop()
    }

    fn wait_conversion(&mut self) -> io::Result<()> {
        if let Some(child) = self.conversion.as_mut() {
            if child.try_wait()?.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "workspace disk conversion helper termination unconfirmed",
                ));
            }
            self.conversion = None;
        }
        Ok(())
    }

    pub(crate) fn stop_child(&mut self) -> io::Result<()> {
        if let Some(worker) = self.guest_control.as_mut() {
            let result = worker.stop(self.timeout);
            if worker.is_finished() {
                self.guest_control = None;
            }
            result?;
        }
        if let Some(machine) = self.machine.as_mut().filter(|_| !self.machine_stopped) {
            if machine.exited()?.is_none() {
                if let Err(error) = machine.terminate()
                    && machine.exited()?.is_none()
                {
                    return Err(io::Error::new(
                        error.kind(),
                        format!(
                            "terminate {} in {}: {error}",
                            self.backend.name(),
                            self.directory.display()
                        ),
                    ));
                }
                let started = Instant::now();
                loop {
                    if machine.exited()?.is_some() {
                        break;
                    }
                    if started.elapsed() >= self.timeout {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!(
                                "reap {} in {} timed out",
                                self.backend.name(),
                                self.directory.display()
                            ),
                        ));
                    }
                    thread::sleep(
                        Duration::from_millis(5)
                            .min(self.timeout.saturating_sub(started.elapsed())),
                    );
                }
            }
            self.machine_stopped = true;
            self.control.take();
        }
        Ok(())
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.stop();
            if !self.cleaned
                && let Some(mut resources) = self.resources.take()
            {
                resources.retain_directory();
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/lifecycle_internals.rs"]
mod tests;
