use std::{
    env,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use nestlet_vmm::sys;
use serde::Deserialize;

use crate::{
    BackendConfig, BridgeAttachment, Host, HostAssets, SystemDiskStore, VzGuest, host::tool,
    install,
};
#[cfg(target_os = "linux")]
use crate::{Firmware, QemuBackend};

mod faults;
pub(crate) mod machines;
mod paging;
pub(crate) mod reason;
mod serve;

pub(crate) use serve::SHUTDOWN_BOUND;
pub use serve::serve_host;

const MAX_MESSAGE_BYTES: usize = 64 * 1024;

fn validate_bridges(bridges: &[String]) -> io::Result<()> {
    let mut seen = std::collections::HashSet::new();
    if bridges
        .iter()
        .all(|bridge| BridgeAttachment::is_valid_bridge_name(bridge) && seen.insert(bridge))
    {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bridges must be unique interface names",
        ))
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn embedded_service(
    storage: &Arc<crate::RuntimeStorage>,
    engine: &crate::VerifiedEngine,
    owner: &Arc<nestlet_vmm::ProcessOwner>,
    max_machines: usize,
    grace: Duration,
    image_cache_limit: u64,
    bridges: Vec<String>,
) -> io::Result<(machines::Service, Arc<QemuBackend>)> {
    validate_bridges(&bridges)?;
    let prefix = Path::new("/verified-engine");
    engine.install_engine(owner, prefix)?;
    let firmware = Firmware {
        code: prefix.join("firmware/OVMF_CODE.fd"),
        vars_template: prefix.join("firmware/OVMF_VARS.fd"),
    };
    let backend = Arc::new(
        QemuBackend::new(
            prefix.join("bin/qemu-system-x86_64"),
            prefix.join("bin/qemu-img"),
        )
        .with_firmware(firmware)
        .with_data_dir(prefix.join("share/qemu"))
        .with_passt(prefix.join("bin/passt"))
        .with_qmp_stream()
        .with_passt_stream()
        .with_process_owner(owner.clone()),
    );
    let host = Arc::new(Host::new_embedded(
        storage,
        engine,
        backend.clone(),
        prefix,
    )?);
    let store = SystemDiskStore::open_volatile(storage)?;
    let runtime = machines::qemu::QemuRuntime::new(
        backend.clone(),
        store.root().to_owned(),
        host,
        Some(prefix.join("bin/qemu-img")),
    );
    let volumes = crate::VolumeStore::open_volatile(storage)?;
    let images = crate::ImageCatalog::open_embedded(storage, crate::ImageLimits::default())?;
    let disk_snapshots =
        crate::disk_snapshots::SnapshotStore::open(&storage.logical_root(), storage.kept())?;
    let prepared = storage.logical_root().join(Host::PREPARED);
    // Machines of earlier runs no longer hold their images. Failing to make room is no reason
    // not to run.
    let _ = images.evict(&prepared, image_cache_limit, &disk_snapshots.images()?);
    let registries = crate::Registries::new(&[crate::RegistryPolicy::docker_hub()])?;
    Ok((
        machines::Service::new_volatile(
            Box::new(runtime),
            store,
            volumes,
            images,
            disk_snapshots,
            max_machines,
            grace,
        )?
        .with_registries(registries)
        .with_image_eviction(prepared, image_cache_limit)
        .with_bridges(bridges)
        .with_networks(None, machines::addressing::Nat::Available, true)
        .with_foreground_guest_statistics(true),
        backend,
    ))
}

/// The optional host configuration: every field has a default, a present file is strict.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    /// [`install::default_socket`] when absent; ignored under `--managed`.
    socket: Option<PathBuf>,
    /// QEMU with tools from `PATH` when absent; on macOS, VZ with a Linux guest.
    #[serde(default)]
    backend: Backend,
    /// Removed; kept only to fail with the replacement instead of "unknown field".
    assets: Option<serde::de::IgnoredAny>,
    /// Removed; same.
    images: Option<serde::de::IgnoredAny>,
    /// Removed; same.
    system: Option<serde::de::IgnoredAny>,
    #[serde(default = "default_lease_ms")]
    lease_ms: u32,
    /// Removed (the CLI no longer reads this file); kept only to fail with the replacement.
    default_image: Option<serde::de::IgnoredAny>,
    /// Removed; same.
    default_shell: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    foreground_guest_statistics: bool,
    /// Machine store; `$XDG_STATE_HOME/nestlet/store` when absent.
    store: Option<PathBuf>,
    /// Shared image cache; `$XDG_STATE_HOME/nestlet/cache` when absent.
    cache_dir: Option<PathBuf>,
    /// `mkfs.ext4`; searched on `PATH` when absent.
    mkfs_ext4: Option<PathBuf>,
    /// OVMF code and variable template; found in the known distribution paths when absent.
    firmware: Option<SystemFirmware>,
    #[serde(default)]
    bridges: Vec<String>,
    /// What a DHCP or empty-bridge request attaches to; must be one of `bridges`.
    default_bridge: Option<String>,
    /// Allow user-mode NAT for machines that ask for it (`false` forbids it); it also needs
    /// `passt`.
    #[serde(default = "default_nat")]
    nat: bool,
    /// `passt`, which serves user-mode NAT; searched on `PATH`, `/usr/sbin` and `/sbin` when
    /// absent.
    passt: Option<PathBuf>,
    #[serde(default = "default_max_machines")]
    max_machines: usize,
    /// The most machines one user may hold at once; no limit besides `max_machines` when absent.
    max_machines_per_user: Option<usize>,
    /// Largest image archive in bytes; the default of `ImageLimits` when absent.
    max_archive_bytes: Option<u64>,
    /// The registries a pull may contact; replaces the default (Docker Hub, anonymous). An empty
    /// list turns pulling off.
    registries: Option<Vec<crate::RegistryPolicy>>,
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

fn default_nat() -> bool {
    true
}

fn default_max_machines() -> usize {
    4
}

/// Machine lease grace in milliseconds when the configuration gives none.
const DEFAULT_LEASE_MS: u32 = 3000;

fn default_lease_ms() -> u32 {
    DEFAULT_LEASE_MS
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SystemFirmware {
    code: PathBuf,
    vars_template: PathBuf,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Backend {
    Qemu {
        qemu: Option<PathBuf>,
        qemu_img: Option<PathBuf>,
    },
    Vz {
        /// The helper of this version when absent.
        helper: Option<PathBuf>,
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

impl Default for Backend {
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            return Backend::Vz {
                helper: None,
                guest: Guest::Linux,
                bundle: None,
            };
        }
        Backend::Qemu {
            qemu: None,
            qemu_img: None,
        }
    }
}

impl Backend {
    /// A macOS guest names its bundle.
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

/// The configuration of a system host, when the file exists: a system host runs as root, so the
/// file must be root's and out of reach of other users.
#[cfg(target_os = "linux")]
fn trusted_system_config(path: &Path) -> io::Result<Option<PathBuf>> {
    use std::os::unix::fs::MetadataExt;
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(invalid(format!(
            "{} must be a regular file owned by root that no one else can write",
            path.display()
        )));
    }
    Ok(Some(path.to_owned()))
}

/// The `0700` directory a default path lives in; an existing directory is left as it is.
fn create_private_dir(path: &Path) -> io::Result<()> {
    sys::create_private_dir_all(path)
}

impl Config {
    /// The configuration file to read: the argument, else `NESTLET_CONFIG`, else
    /// `$XDG_CONFIG_HOME/nestlet/host.json` when it exists. `None` means all defaults.
    fn locate(argument: Option<&Path>) -> io::Result<Option<PathBuf>> {
        #[cfg(target_os = "linux")]
        if install::is_system() {
            return trusted_system_config(Path::new(install::SYSTEM_CONFIG));
        }
        if let Some(path) = argument {
            return Ok(Some(path.to_owned()));
        }
        if let Some(path) = env::var_os("NESTLET_CONFIG").filter(|path| !path.is_empty()) {
            return Ok(Some(path.into()));
        }
        let Ok(home) = install::config_home() else {
            return Ok(None);
        };
        let path = home.join("nestlet/host.json");
        match fs::metadata(&path) {
            Ok(_) => Ok(Some(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The located configuration, or the defaults when there is none.
    pub(crate) fn open(argument: Option<&Path>) -> io::Result<Self> {
        match Self::locate(argument)? {
            Some(path) => Self::load(&path),
            None => Self::parse(b"{}"),
        }
    }

    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(invalid("host configuration exceeds 64 KiB"));
        }
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> io::Result<Self> {
        let config: Self = serde_json::from_slice(bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid host JSON configuration: {error}"),
            )
        })?;
        if config.images.is_some() {
            return Err(invalid(
                "invalid host JSON configuration: removed field `images`: use the image catalog; `nestlet run <ref>` or `builder().image(ref)` pull an image, `loadImage` loads an archive",
            ));
        }
        if config.assets.is_some() {
            return Err(invalid(
                "invalid host JSON configuration: removed field `assets`: guest assets are resolved from the install location (`nestlet daemon install`, `$XDG_DATA_HOME/nestlet/guest/<version>/`); delete the field",
            ));
        }
        if config.system.is_some() {
            return Err(invalid(
                "invalid host JSON configuration: removed field `system`: move its fields (`store`, `firmware`, `bridges`, ...) to the top level",
            ));
        }
        for (present, name) in [
            (config.default_image.is_some(), "default_image"),
            (config.default_shell.is_some(), "default_shell"),
        ] {
            if present {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "invalid host JSON configuration: removed field `{name}`: bare `nestlet run` uses `alpine` and `/bin/sh`; pass the image and command (`nestlet run -it debian /bin/bash`)"
                    ),
                ));
            }
        }
        config.backend.validate()?;
        config.validate_machines()?;
        config.validate_system()?;
        Ok(config)
    }

    /// Refuse the fields that name what a host of this system does not have.
    fn validate_system(&self) -> io::Result<()> {
        let system = match self.backend {
            Backend::Vz { .. } => "macOS",
            Backend::Qemu { .. } if cfg!(windows) => "Windows",
            Backend::Qemu { .. } => return Ok(()),
        };
        for (present, field, feature) in [
            (!self.bridges.is_empty(), "bridges", "bridges are"),
            (self.build.is_some(), "build", "image builds are"),
            (self.firmware.is_some(), "firmware", "system disks are"),
            (self.passt.is_some(), "passt", "passt is"),
        ] {
            if present {
                return Err(invalid(format!(
                    "invalid host JSON configuration: field `{field}`: {feature} not available on {system}; delete the field"
                )));
            }
        }
        Ok(())
    }

    /// The socket to bind or connect to.
    pub(crate) fn socket(&self) -> io::Result<PathBuf> {
        match &self.socket {
            Some(socket) => Ok(socket.clone()),
            None => install::default_socket(),
        }
    }

    /// The machine store, without creating it.
    fn store_path(&self) -> io::Result<PathBuf> {
        match &self.store {
            Some(store) => Ok(store.clone()),
            None => Ok(install::state_dir()?.join("store")),
        }
    }

    fn cache_path(&self) -> io::Result<PathBuf> {
        match &self.cache_dir {
            Some(cache) => Ok(cache.clone()),
            None => Ok(install::state_dir()?.join("cache")),
        }
    }

    fn validate_machines(&self) -> io::Result<()> {
        if self
            .store
            .iter()
            .chain(&self.cache_dir)
            .chain(
                self.firmware
                    .iter()
                    .flat_map(|f| [&f.code, &f.vars_template]),
            )
            .any(|path| !path.is_absolute())
        {
            return Err(invalid(
                "store, cache_dir and firmware paths must be absolute",
            ));
        }
        if !(1..=64).contains(&self.max_machines) {
            return Err(invalid("max_machines out of range"));
        }
        if self.max_machines_per_user == Some(0) {
            return Err(invalid("max_machines_per_user must be at least 1"));
        }
        validate_bridges(&self.bridges)?;
        if self
            .default_bridge
            .as_ref()
            .is_some_and(|default| !self.bridges.contains(default))
        {
            return Err(invalid("default_bridge must be one of the bridges"));
        }
        Ok(())
    }

    fn validate_host(&self) -> io::Result<()> {
        if !(1_000..=300_000).contains(&self.lease_ms) {
            return Err(invalid("host lease out of range"));
        }
        faults::check(self.faults.as_ref())?;
        Ok(())
    }

    /// The host of this configuration: guest assets from the install location, the cache
    /// directory created.
    fn host(&self) -> io::Result<Host> {
        let cache_dir = self.cache_path()?;
        create_private_dir(&cache_dir)?;
        // Image preparation runs under `.run`; a host that died leaves its VM there.
        nestlet_vmm::orphans::reap_dead_hosts(&cache_dir.join(".run"))?;
        let assets = host_assets(
            install::guest_assets()?,
            cache_dir,
            self.backend.clone(),
            self.mkfs_ext4.clone(),
        )?;
        Host::new(assets)
    }

    /// The QEMU that runs machines, with its firmware and its network, and its `qemu-img`.
    #[cfg(target_os = "linux")]
    fn qemu(
        &self,
        qemu: Option<PathBuf>,
        qemu_img: Option<PathBuf>,
    ) -> io::Result<(QemuBackend, PathBuf)> {
        let (code, vars_template) = match &self.firmware {
            Some(firmware) => (firmware.code.clone(), firmware.vars_template.clone()),
            None => install::find_firmware()?,
        };
        let firmware = Firmware {
            code,
            vars_template,
        };
        for (field, path) in [
            ("code", &firmware.code),
            ("vars_template", &firmware.vars_template),
        ] {
            if !path.is_file() {
                return Err(invalid(format!(
                    "firmware {field} {} is not a file: install your distribution's OVMF/edk2 package or fix `firmware` in the host configuration",
                    path.display()
                )));
            }
        }
        let qemu_img = tool("qemu-img", qemu_img)?;
        let backend = QemuBackend::new(tool("qemu-system-x86_64", qemu)?, qemu_img.clone())
            .with_firmware(firmware);
        // A passt the operator names must work; one that is merely absent only turns NAT off.
        let passt = match &self.passt {
            Some(path) if !path.is_absolute() => {
                return Err(invalid("the passt override must be an absolute path"));
            }
            Some(path) => Some(tool("passt", Some(path.clone()))?),
            None => tool("passt", None).ok(),
        };
        let backend = match passt {
            Some(passt) if install::is_system() => backend
                .with_passt(passt)
                .with_passt_dir(install::private_passt_dir()?),
            Some(passt) => backend.with_passt(passt),
            None => backend,
        };
        let backend = crate::host::with_test_network(backend);
        Ok((backend, qemu_img))
    }

    fn into_service(mut self, host: Arc<Host>, ttl: Duration) -> io::Result<machines::Service> {
        let system = install::is_system();
        let store_dir = self.store_path()?;
        faults::install(self.faults.take());
        let (backend, qemu_img): (Arc<dyn nestlet_vmm::Backend>, _) = match &self.backend {
            // A macOS guest runs no images, and those are what a VZ host has machines of.
            Backend::Vz {
                guest: Guest::MacOs,
                ..
            } => return Ok(machines::Service::unconfigured()),
            Backend::Vz { .. } => (host.backend().clone(), None),
            // Without system disks, machines need nothing that preparing an image does not.
            #[cfg(not(target_os = "linux"))]
            Backend::Qemu { qemu_img, .. } => (
                host.backend().clone(),
                Some(tool("qemu-img", qemu_img.clone())?),
            ),
            #[cfg(target_os = "linux")]
            Backend::Qemu { qemu, qemu_img } => {
                let (backend, qemu_img) = self.qemu(qemu.clone(), qemu_img.clone())?;
                (Arc::new(backend), Some(qemu_img))
            }
        };
        let store = SystemDiskStore::open(&store_dir)?;
        #[cfg(unix)]
        if backend.disks().overlay_format() == crate::DiskFormat::Raw {
            one_volume([store.root(), &self.cache_path()?, host.boot_image()])?;
        }
        let user_network = backend.capabilities().user_network;
        let nat = match (self.nat, user_network) {
            (false, _) => machines::addressing::Nat::Forbidden,
            (true, None) => machines::addressing::Nat::NoPasst,
            (true, Some(_)) => machines::addressing::Nat::Available,
        };
        let forwards = user_network.is_some_and(|network| network.host_forwards);
        let runtime =
            machines::qemu::QemuRuntime::new(backend, store.root().to_owned(), host, qemu_img);
        let volumes = crate::VolumeStore::open_for_mode(store.root(), system)?;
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
        let registries = crate::Registries::new(
            &self
                .registries
                .unwrap_or_else(|| vec![crate::RegistryPolicy::docker_hub()]),
        )?;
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
        let kept = crate::kept::MachineStore::open(store.root())?;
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
            let service = service
                .with_system(system)
                .with_user_machine_limit(self.max_machines_per_user)
                .with_registries(registries)
                .with_networks(self.default_bridge, nat, forwards);
            match build {
                Some(settings) => service.with_build(settings),
                None => service,
            }
            .with_kept(kept)
        })
    }
}

/// Raw disks are cloned, which a file system does only within itself: refuse paths on several
/// before a machine fails for it.
#[cfg(unix)]
fn one_volume(paths: [&Path; 3]) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let [store, cache, guest] = paths;
    let volume = |path: &Path| fs::metadata(path).map(|meta| meta.dev());
    if volume(store)? == volume(cache)? && volume(store)? == volume(guest)? {
        return Ok(());
    }
    Err(invalid(format!(
        "the machine store {}, the image cache {} and the guest files {} must be on one volume: move them, or set `store` and `cache_dir` in the host configuration",
        store.display(),
        cache.display(),
        guest.display()
    )))
}

/// The files and tools of a host; overrides and the cache directory must be absolute.
fn host_assets(
    guest: install::GuestAssets,
    cache_dir: PathBuf,
    backend: Backend,
    mkfs_ext4: Option<PathBuf>,
) -> io::Result<HostAssets> {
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
            let overrides = vec![helper.clone(), bundle.clone()];
            let guest = match (guest, bundle) {
                (Guest::MacOs, Some(bundle)) => VzGuest::MacOs { bundle },
                _ => VzGuest::Linux,
            };
            (BackendConfig::Vz { helper, guest }, overrides)
        }
    };
    if std::iter::once(&cache_dir)
        .chain(overrides.iter().flatten())
        .chain(&mkfs_ext4)
        .any(|p| !p.is_absolute())
    {
        return Err(invalid(
            "host asset paths and tool overrides must be absolute",
        ));
    }
    Ok(HostAssets {
        kernel: guest.kernel,
        initramfs: guest.initramfs,
        boot_image: guest.boot_image,
        blank_disk: guest.blank_disk,
        firmware: guest.firmware,
        cache_dir,
        backend,
        mkfs_ext4,
    })
}

/// The configuration file a host would read (`NESTLET_CONFIG`, else the user's `host.json` when it
/// exists); `None` means defaults.
#[doc(hidden)]
pub fn locate_host_config() -> io::Result<Option<PathBuf>> {
    Config::locate(None)
}

/// The machine store a configuration file selects (default `$XDG_STATE_HOME/nestlet/store`).
#[doc(hidden)]
pub fn host_store(config_file: &Path) -> io::Result<PathBuf> {
    Config::load(config_file)?.store_path()
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

#[cfg(test)]
#[path = "../tests/unit/host_grpc_launcher.rs"]
mod tests;
