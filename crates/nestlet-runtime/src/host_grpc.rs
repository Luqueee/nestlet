use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::Deserialize;
use tokio::net::{UnixListener, UnixStream};
use tokio_stream::{Stream, StreamExt, wrappers::UnixListenerStream};

use crate::{
    BackendConfig, BridgeAttachment, Firmware, Host, HostAssets, QemuBackend, SystemDiskStore,
    VzGuest, host::tool,
};

mod driver;
mod faults;
pub(crate) mod machines;
mod paging;
pub(crate) mod reason;
mod state;
pub(crate) mod wire {
    tonic::include_proto!("nestlet.host.v1");
}

const MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) socket: PathBuf,
    assets: Assets,
    backend: Backend,
    #[serde(default)]
    pub(crate) images: BTreeMap<String, PathBuf>,
    #[serde(default = "default_lease_ms")]
    lease_ms: u32,
    #[serde(default = "default_max_records")]
    max_records: usize,
    #[serde(default = "default_max_active")]
    max_active: usize,
    pub(crate) default_image: Option<String>,
    pub(crate) default_shell: Option<Vec<String>>,
    #[serde(default)]
    foreground_guest_statistics: bool,
    /// Present only on a host that serves machines booted from system disks.
    system: Option<System>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct System {
    store: PathBuf,
    firmware: SystemFirmware,
    #[serde(default)]
    bridges: Vec<String>,
    /// What a DHCP or empty-bridge request attaches to; must be one of `bridges`.
    default_bridge: Option<String>,
    /// Offer user-mode NAT to machines; only where the backend provides it.
    #[serde(default)]
    nat: bool,
    #[serde(default = "default_max_machines")]
    max_machines: usize,
    /// Largest single volume in bytes; the default of `VolumeLimits` when absent.
    max_volume_bytes: Option<u64>,
    /// Sum of all volume sizes in bytes; the default of `VolumeLimits` when absent.
    volume_quota_bytes: Option<u64>,
    /// Largest image archive in bytes; the default of `ImageLimits` when absent.
    max_archive_bytes: Option<u64>,
    /// The registries a pull may contact; none means pulling is off.
    #[serde(default)]
    registries: Vec<crate::RegistryPolicy>,
    /// Present only on a host that builds images.
    build: Option<BuildConfig>,
    /// Test-only faults; a host without the `fault-injection` feature refuses the section.
    faults: Option<faults::Config>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildConfig {
    /// The sealed system disk generation holding BuildKit (see `build-builder.sh`).
    disk_id: String,
    /// Networks a build may ask for; each must also be listed in `bridges`.
    #[serde(default)]
    networks: Vec<String>,
    cache_bytes: Option<u64>,
    max_context_bytes: Option<u64>,
    output_bytes: Option<u64>,
    #[serde(default = "default_build_cpus")]
    cpus: u32,
    #[serde(default = "default_build_memory_mib")]
    memory_mib: u32,
}

fn default_build_cpus() -> u32 {
    2
}

fn default_build_memory_mib() -> u32 {
    2048
}

fn default_max_machines() -> usize {
    4
}

/// Lease time-to-live in milliseconds when the configuration gives none.
const DEFAULT_LEASE_MS: u32 = 3000;
/// Machine records kept when the configuration gives none.
const DEFAULT_MAX_RECORDS: usize = 128;
/// Machines running at once when the configuration gives none.
const DEFAULT_MAX_ACTIVE: usize = 16;

fn default_lease_ms() -> u32 {
    DEFAULT_LEASE_MS
}

fn default_max_records() -> usize {
    DEFAULT_MAX_RECORDS
}

fn default_max_active() -> usize {
    DEFAULT_MAX_ACTIVE
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SystemFirmware {
    code: PathBuf,
    vars_template: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assets {
    kernel: PathBuf,
    initramfs: PathBuf,
    boot_image: PathBuf,
    blank_disk: PathBuf,
    cache_dir: PathBuf,
    mkfs_ext4: Option<PathBuf>,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Backend {
    Qemu {
        qemu: Option<PathBuf>,
        qemu_img: Option<PathBuf>,
    },
    Vz {
        helper: PathBuf,
        #[serde(default)]
        guest: Guest,
        bundle: Option<PathBuf>,
    },
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Guest {
    #[default]
    Linux,
    MacOs,
}

impl Backend {
    /// A VZ backend names its guest, and a macOS guest names its bundle.
    fn validate(&self) -> io::Result<()> {
        if let Backend::Vz { guest, bundle, .. } = self {
            match (guest, bundle) {
                (Guest::MacOs, None) => return Err(invalid("a vz macOS guest needs a bundle")),
                (Guest::Linux, Some(_)) => {
                    return Err(invalid("a bundle is only valid with the vz macOS guest"));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl System {
    fn validate(&self) -> io::Result<()> {
        if ![
            &self.store,
            &self.firmware.code,
            &self.firmware.vars_template,
        ]
        .iter()
        .all(|path| path.is_absolute())
        {
            return Err(invalid("system paths must be absolute"));
        }
        if !(1..=64).contains(&self.max_machines) {
            return Err(invalid("system max_machines out of range"));
        }
        let mut seen = std::collections::HashSet::new();
        if !self
            .bridges
            .iter()
            .all(|bridge| BridgeAttachment::is_valid_bridge_name(bridge) && seen.insert(bridge))
        {
            return Err(invalid("system bridges must be unique interface names"));
        }
        if self
            .default_bridge
            .as_ref()
            .is_some_and(|default| !self.bridges.contains(default))
        {
            return Err(invalid("system default_bridge must be one of the bridges"));
        }
        Ok(())
    }

    fn into_service(
        self,
        backend: &Backend,
        host: Arc<Host>,
        ttl: Duration,
    ) -> io::Result<machines::Service> {
        let Backend::Qemu { qemu, qemu_img } = backend else {
            return Err(invalid("system disks need the qemu backend"));
        };
        faults::install(self.faults);
        let firmware = Firmware {
            code: self.firmware.code,
            vars_template: self.firmware.vars_template,
        };
        if !firmware.code.is_file() || !firmware.vars_template.is_file() {
            return Err(invalid("system firmware files must exist"));
        }
        let store = SystemDiskStore::open(&self.store)?;
        let backend = QemuBackend::new(
            tool("qemu-system-x86_64", qemu.clone())?,
            tool("qemu-img", qemu_img.clone())?,
        )
        .with_firmware(firmware);
        let nat = self.nat
            && nestlet_vmm::Backend::capabilities(&backend)
                .user_network
                .is_some();
        let forwards = nestlet_vmm::Backend::capabilities(&backend)
            .user_network
            .is_some_and(|network| network.host_forwards);
        let runtime = machines::QemuRuntime::new(
            Arc::new(backend),
            store.root().to_owned(),
            host,
            tool("qemu-img", qemu_img.clone())?,
        );
        let defaults = crate::VolumeLimits::default();
        let volumes = crate::VolumeStore::open(
            store.root(),
            crate::VolumeLimits {
                max_volume_bytes: self.max_volume_bytes.unwrap_or(defaults.max_volume_bytes),
                total_bytes: self.volume_quota_bytes.unwrap_or(defaults.total_bytes),
            },
        )?;
        let image_defaults = crate::ImageLimits::default();
        let images = crate::ImageCatalog::open(
            store.root(),
            crate::ImageLimits {
                max_archive_bytes: self
                    .max_archive_bytes
                    .unwrap_or(image_defaults.max_archive_bytes),
                ..image_defaults
            },
        )?;
        let registries = crate::Registries::new(&self.registries)?;
        let build = self
            .build
            .map(|build| {
                if let Some(unknown) = build
                    .networks
                    .iter()
                    .find(|name| !self.bridges.contains(name))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("build network {unknown} is not one of the bridges"),
                    ));
                }
                Ok(crate::build::BuildSettings {
                    disk_id: build.disk_id,
                    networks: build.networks,
                    cache_bytes: build
                        .cache_bytes
                        .unwrap_or(crate::build::BuildSettings::DEFAULT_CACHE),
                    max_context_bytes: build
                        .max_context_bytes
                        .unwrap_or(crate::build::BuildSettings::DEFAULT_CONTEXT),
                    output_bytes: build
                        .output_bytes
                        .unwrap_or(crate::build::BuildSettings::DEFAULT_OUTPUT),
                    cpus: build.cpus,
                    memory_mib: build.memory_mib,
                })
            })
            .transpose()?;
        machines::Service::new(
            Box::new(runtime),
            store,
            volumes,
            images,
            self.bridges,
            self.max_machines,
            ttl,
        )
        .map(|service| {
            let service = service.with_registries(registries).with_networks(
                self.default_bridge,
                nat,
                forwards,
            );
            match build {
                Some(settings) => service.with_build(settings),
                None => service,
            }
        })
    }
}

impl Config {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(invalid("host configuration exceeds 64 KiB"));
        }
        let config: Self = serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid host JSON configuration: {error}"),
            )
        })?;
        config.backend.validate()?;
        if let Some(system) = &config.system {
            if !matches!(config.backend, Backend::Qemu { .. }) {
                return Err(invalid("system disks need the qemu backend"));
            }
            system.validate()?;
        }
        Ok(config)
    }

    fn validate_host(&self) -> io::Result<()> {
        if !(1_000..=300_000).contains(&self.lease_ms)
            || !(1..=1_024).contains(&self.max_records)
            || !(1..=64.min(self.max_records)).contains(&self.max_active)
        {
            return Err(invalid("host lease or capacity out of range"));
        }
        faults::check(
            self.system
                .as_ref()
                .and_then(|system| system.faults.as_ref()),
        )?;
        if self.images.is_empty()
            || self.images.iter().any(|(id, path)| {
                id.is_empty() || id.len() > 128 || !path.is_absolute() || !path.is_dir()
            })
        {
            return Err(invalid(
                "catalog requires image IDs and absolute local directories",
            ));
        }
        Ok(())
    }
}

impl Assets {
    fn into_host(self, backend: Backend) -> io::Result<Host> {
        let (backend, overrides) = match backend {
            Backend::Qemu { qemu, qemu_img } => {
                let overrides = [qemu.clone(), qemu_img.clone()];
                (BackendConfig::Qemu { qemu, qemu_img }, overrides.to_vec())
            }
            Backend::Vz {
                helper,
                guest,
                bundle,
            } => {
                let overrides = vec![Some(helper.clone()), bundle.clone()];
                let guest = match (guest, bundle) {
                    (Guest::MacOs, Some(bundle)) => VzGuest::MacOs { bundle },
                    _ => VzGuest::Linux,
                };
                (BackendConfig::Vz { helper, guest }, overrides)
            }
        };
        let required = [
            &self.kernel,
            &self.initramfs,
            &self.boot_image,
            &self.blank_disk,
            &self.cache_dir,
        ];
        if required
            .into_iter()
            .chain(overrides.iter().flatten())
            .chain(&self.mkfs_ext4)
            .any(|p| !p.is_absolute())
        {
            return Err(invalid(
                "host asset paths and tool overrides must be absolute",
            ));
        }
        Host::new(HostAssets {
            kernel: self.kernel,
            initramfs: self.initramfs,
            boot_image: self.boot_image,
            blank_disk: self.blank_disk,
            cache_dir: self.cache_dir,
            backend,
            mkfs_ext4: self.mkfs_ext4,
        })
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn bind(socket: &Path) -> io::Result<UnixListener> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute() && socket.file_name().is_some())
        .ok_or_else(|| invalid("socket must have an absolute path"))?;
    let metadata = fs::symlink_metadata(dir)?;
    if !metadata.is_dir()
        || metadata.mode() & 0o7777 != 0o700
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(invalid(
            "socket directory must be owned by this user with mode 0700",
        ));
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Whether a peer may use the socket: only the user the host runs as. A peer whose credentials
/// cannot be read (`None`) is refused, and root is not special.
fn peer_allowed(peer_uid: Option<u32>, host_uid: u32) -> bool {
    peer_uid == Some(host_uid)
}

/// Keeps the connections of `host_uid` and closes every other one before a request is read: the
/// check behind the directory and socket modes, for a mode relaxed after start or a descriptor
/// handed to another user's process. Processes of the same user are not told apart.
fn only_host_user(
    incoming: impl Stream<Item = io::Result<UnixStream>>,
    host_uid: u32,
) -> impl Stream<Item = io::Result<UnixStream>> {
    incoming.filter(move |accepted| {
        let Ok(stream) = accepted else { return true };
        let uid = stream.peer_cred().ok().map(|credentials| credentials.uid());
        let allowed = peer_allowed(uid, host_uid);
        if !allowed {
            match uid {
                Some(uid) => eprintln!("nestlet-host: refused a connection from uid {uid}"),
                None => eprintln!("nestlet-host: refused a connection with unreadable credentials"),
            }
        }
        allowed
    })
}

/// Start the private per-session host service from the launcher's JSON configuration.
pub async fn serve_host(config_file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load(config_file)?;
    config.validate_host()?;
    let host = Arc::new(config.assets.into_host(config.backend.clone())?);
    let ttl = Duration::from_millis(config.lease_ms.into());
    let machines = match config.system {
        Some(system) => system
            .into_service(&config.backend, host.clone(), ttl)?
            .with_foreground_guest_statistics(config.foreground_guest_statistics)
            .with_configured_images(config.images.clone()),
        None => machines::Service::unconfigured(),
    };
    /// Image archive chunks are 1 MiB; the rest of the machines service sends far less.
    const MACHINES_MESSAGE_BYTES: usize = 2 * 1024 * 1024;
    let listener = bind(&config.socket)?;
    let service = state::Service::new(
        Arc::new(driver::RuntimeDriver(host)),
        config.images,
        ttl,
        config.max_records,
        config.max_active,
        config.foreground_guest_statistics,
    );
    // A connection that goes silent is dropped, which ends its owner streams.
    let (interval, timeout) = machines::keepalive(ttl);
    let server = tonic::transport::Server::builder()
        .http2_keepalive_interval(Some(interval))
        .http2_keepalive_timeout(Some(timeout))
        .add_service(
            wire::workspaces_service_server::WorkspacesServiceServer::new(service.clone())
                .max_decoding_message_size(MAX_MESSAGE_BYTES),
        )
        .add_service(
            machines::wire::machines_service_server::MachinesServiceServer::new(machines.clone())
                .max_decoding_message_size(MACHINES_MESSAGE_BYTES),
        )
        .serve_with_incoming(only_host_user(
            UnixListenerStream::new(listener),
            rustix::process::geteuid().as_raw(),
        ));
    tokio::pin!(server);
    let mut timer = tokio::time::interval(machines::sweep(ttl));
    loop {
        tokio::select! {
            result = &mut server => return result.map_err(Into::into),
            _ = timer.tick() => {
                service.expire();
                let machines = machines.clone();
                let sweep = tokio::task::spawn_blocking(move || machines.expire());
                tokio::select! {
                    result = &mut server => return result.map_err(Into::into),
                    result = sweep => { result?; }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/host_grpc_launcher.rs"]
mod tests;
