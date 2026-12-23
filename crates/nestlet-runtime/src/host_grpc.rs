use std::{
    env,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::Deserialize;
use tokio::net::{UnixListener, UnixStream};
use tokio_stream::{Stream, StreamExt, wrappers::UnixListenerStream};

use crate::{
    BackendConfig, BridgeAttachment, Firmware, Host, HostAssets, QemuBackend, SystemDiskStore,
    VzGuest, host::tool, install,
};

mod faults;
pub(crate) mod machines;
mod paging;
pub(crate) mod reason;

const MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[cfg(target_os = "linux")]
pub(crate) fn embedded_service(
    storage: &Arc<crate::RuntimeStorage>,
    engine: &crate::VerifiedEngine,
    owner: &Arc<nestlet_vmm::ProcessOwner>,
    max_machines: usize,
    grace: Duration,
    image_cache_limit: u64,
) -> io::Result<(machines::Service, Arc<QemuBackend>)> {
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
        prefix.join("bin/qemu-img"),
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
        .with_networks(None, machines::addressing::Nat::Available, true)
        .with_foreground_guest_statistics(true),
        backend,
    ))
}

/// The optional host configuration: every field has a default, a present file is strict.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    /// `$XDG_RUNTIME_DIR/nestlet/host.sock` when absent; ignored under `--managed`.
    socket: Option<PathBuf>,
    /// QEMU with tools from `PATH` when absent.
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

impl Default for Backend {
    fn default() -> Self {
        Backend::Qemu {
            qemu: None,
            qemu_img: None,
        }
    }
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

/// The configuration of a system host, when the file exists: a system host runs as root, so the
/// file must be root's and out of reach of other users.
fn trusted_system_config(path: &Path) -> io::Result<Option<PathBuf>> {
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
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

impl Config {
    /// The configuration file to read: the argument, else `NESTLET_CONFIG`, else
    /// `$XDG_CONFIG_HOME/nestlet/host.json` when it exists. `None` means all defaults.
    fn locate(argument: Option<&Path>) -> io::Result<Option<PathBuf>> {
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
        Ok(config)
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
        let mut seen = std::collections::HashSet::new();
        if !self
            .bridges
            .iter()
            .all(|bridge| BridgeAttachment::is_valid_bridge_name(bridge) && seen.insert(bridge))
        {
            return Err(invalid("bridges must be unique interface names"));
        }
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

    fn into_service(self, host: Arc<Host>, ttl: Duration) -> io::Result<machines::Service> {
        let Backend::Qemu { qemu, qemu_img } = &self.backend else {
            // A VZ host serves no machines.
            return Ok(machines::Service::unconfigured());
        };
        let (qemu, qemu_img) = (qemu.clone(), qemu_img.clone());
        let system = install::is_system();
        let store_dir = self.store_path()?;
        faults::install(self.faults);
        let (code, vars_template) = match self.firmware {
            Some(firmware) => (firmware.code, firmware.vars_template),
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
        let store = SystemDiskStore::open(&store_dir)?;
        let mut backend = QemuBackend::new(
            tool("qemu-system-x86_64", qemu.clone())?,
            tool("qemu-img", qemu_img.clone())?,
        )
        .with_firmware(firmware);
        // A passt the operator names must work; one that is merely absent only turns NAT off.
        let passt = match self.passt {
            Some(path) if !path.is_absolute() => {
                return Err(invalid("the passt override must be an absolute path"));
            }
            Some(path) => Some(tool("passt", Some(path))?),
            None => tool("passt", None).ok(),
        };
        if let Some(passt) = passt {
            backend = backend.with_passt(passt);
            if system {
                backend = backend.with_passt_dir(install::private_passt_dir()?);
            }
        }
        let nat = match (
            self.nat,
            nestlet_vmm::Backend::capabilities(&backend).user_network,
        ) {
            (false, _) => machines::addressing::Nat::Forbidden,
            (true, None) => machines::addressing::Nat::NoPasst,
            (true, Some(_)) => machines::addressing::Nat::Available,
        };
        let forwards = nestlet_vmm::Backend::capabilities(&backend)
            .user_network
            .is_some_and(|network| network.host_forwards);
        let runtime = machines::qemu::QemuRuntime::new(
            Arc::new(backend),
            store.root().to_owned(),
            host,
            tool("qemu-img", qemu_img.clone())?,
        );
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
            let overrides = vec![Some(helper.clone()), bundle.clone()];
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

fn bind(socket: &Path) -> io::Result<UnixListener> {
    if install::is_system() {
        return bind_with(socket, 0o755, 0o666);
    }
    bind_with(socket, 0o700, 0o600)
}

/// Bind `socket` in a directory that already has `dir_mode` and is the host's own, and give the
/// socket `socket_mode`.
fn bind_with(socket: &Path, dir_mode: u32, socket_mode: u32) -> io::Result<UnixListener> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute() && socket.file_name().is_some())
        .ok_or_else(|| invalid("socket must have an absolute path"))?;
    let metadata = fs::symlink_metadata(dir)?;
    if !metadata.is_dir()
        || metadata.mode() & 0o7777 != dir_mode
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(invalid(format!(
            "socket directory must be owned by this user with mode {dir_mode:04o}"
        )));
    }
    let listener = UnixListener::bind(socket).map_err(|error| {
        if error.kind() != io::ErrorKind::AddrInUse {
            return error;
        }
        // No probing connect: it would make systemd start the service for a held socket.
        io::Error::new(
            error.kind(),
            format!(
                "{} is already in use: another host serves it, systemd holds it (`systemctl --user stop nestletd.socket nestletd.service` to run a foreground host), or a stale socket file is left (remove it)",
                socket.display()
            ),
        )
    })?;
    fs::set_permissions(socket, fs::Permissions::from_mode(socket_mode))?;
    Ok(listener)
}

/// The descriptor systemd passes first (`SD_LISTEN_FDS_START`).
const LISTEN_FD: std::os::fd::RawFd = 3;

fn socket_option(fd: std::os::fd::RawFd, name: libc::c_int) -> io::Result<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut length = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `value` and `length` describe a writable c_int; an invalid fd only yields an error.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            name,
            (&raw mut value).cast(),
            &raw mut length,
        )
    };
    if result == 0 {
        Ok(value)
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The listening socket systemd passed, per `sd_listen_fds`: `listen_pid` must be this process
/// (`pid`) and `listen_fds` exactly one descriptor, `fd`, which must be a listening Unix stream
/// socket. `Ok(None)` means no socket is meant for this process (the reason of a PID mismatch
/// goes to the log); a descriptor that is meant for it but unusable is an error. The adopted
/// descriptor is close-on-exec so machines' processes never inherit it.
fn adopt_listener(
    listen_pid: Option<std::ffi::OsString>,
    listen_fds: Option<std::ffi::OsString>,
    pid: u32,
    fd: std::os::fd::RawFd,
) -> io::Result<Option<std::os::unix::net::UnixListener>> {
    use std::os::fd::FromRawFd;
    let (Some(listen_pid), Some(listen_fds)) = (listen_pid, listen_fds) else {
        return Ok(None);
    };
    let parse =
        |value: &std::ffi::OsString| value.to_str().and_then(|text| text.parse::<u64>().ok());
    if parse(&listen_pid) != Some(pid.into()) {
        eprintln!(
            "nestletd: ignoring LISTEN_FDS: LISTEN_PID {listen_pid:?} is not this process ({pid})"
        );
        return Ok(None);
    }
    match parse(&listen_fds) {
        Some(0) => return Ok(None),
        Some(1) => {}
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("LISTEN_FDS is {listen_fds:?}: the host serves exactly one socket"),
            ));
        }
    }
    let unusable = |why: String| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("inherited descriptor {fd} is not a listening Unix stream socket: {why}"),
        )
    };
    let domain = socket_option(fd, libc::SO_DOMAIN).map_err(|e| unusable(e.to_string()))?;
    let kind = socket_option(fd, libc::SO_TYPE).map_err(|e| unusable(e.to_string()))?;
    let listening = socket_option(fd, libc::SO_ACCEPTCONN).map_err(|e| unusable(e.to_string()))?;
    if domain != libc::AF_UNIX || kind != libc::SOCK_STREAM || listening == 0 {
        return Err(unusable("wrong domain, type or not listening".into()));
    }
    // SAFETY: the activation protocol hands this descriptor to this process, and it was just
    // checked to be a socket; nothing else owns it.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
    // SAFETY: plain flag change on the descriptor we now own.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    listener.set_nonblocking(true)?;
    Ok(Some(listener))
}

/// Take the socket systemd passed (if any) and clear the activation variables so no child
/// process mistakes them for its own.
fn inherited_listener() -> io::Result<Option<UnixListener>> {
    let take = |name: &str| {
        let value = env::var_os(name);
        // SAFETY: called at host start, before the runtime has spawned any thread.
        unsafe { env::remove_var(name) };
        value
    };
    let (pid, fds) = (take("LISTEN_PID"), take("LISTEN_FDS"));
    take("LISTEN_FDNAMES");
    adopt_listener(pid, fds, std::process::id(), LISTEN_FD)?
        .map(UnixListener::from_std)
        .transpose()
}

/// Who may use the socket: a user host serves only its own user, a system host every user whose
/// credentials it can read (the caller of each request is that user).
#[derive(Clone, Copy)]
enum Admission {
    User(u32),
    Anyone,
}

impl Admission {
    fn of_this_host() -> Self {
        if install::is_system() {
            Self::Anyone
        } else {
            Self::User(rustix::process::geteuid().as_raw())
        }
    }
}

/// Whether a peer may use the socket. A peer whose credentials cannot be read (`None`) is
/// refused, and in a user host root is not special.
fn peer_allowed(peer_uid: Option<u32>, admission: Admission) -> bool {
    match (peer_uid, admission) {
        (None, _) => false,
        (Some(uid), Admission::User(host)) => uid == host,
        (Some(_), Admission::Anyone) => true,
    }
}

/// Keeps the connections `admission` allows and closes every other one before a request is read:
/// the check behind the directory and socket modes, for a mode relaxed after start or a
/// descriptor handed to another user's process. In a user host, processes of its user are not
/// told apart.
fn admit(
    incoming: impl Stream<Item = io::Result<UnixStream>>,
    admission: Admission,
) -> impl Stream<Item = io::Result<UnixStream>> {
    incoming.filter(move |accepted| {
        let Ok(stream) = accepted else { return true };
        let uid = stream.peer_cred().ok().map(|credentials| credentials.uid());
        let allowed = peer_allowed(uid, admission);
        if !allowed {
            match uid {
                Some(uid) => eprintln!("nestletd: refused a connection from uid {uid}"),
                None => eprintln!("nestletd: refused a connection with unreadable credentials"),
            }
        }
        allowed
    })
}

/// The most a shutdown takes to destroy the machines: the time a machine's own teardown may take
/// (`machines::qemu::SHUTDOWN_TIMEOUT`) and some margin for the others and for the cleanup around it.
/// `nestlet daemon install` gives the service a stop timeout above this.
pub(crate) const SHUTDOWN_BOUND: Duration = Duration::from_secs(40);

/// What a killed shutdown waits for the processes it killed to be reaped.
const FORCE_WAIT: Duration = Duration::from_secs(5);

/// The signals that end the host.
struct Terminations([tokio::signal::unix::Signal; 3], [&'static str; 3]);

impl Terminations {
    fn new() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self(
            [
                signal(SignalKind::terminate())?,
                signal(SignalKind::interrupt())?,
                signal(SignalKind::hangup())?,
            ],
            ["SIGTERM", "SIGINT", "SIGHUP"],
        ))
    }

    async fn next(&mut self) -> &'static str {
        let [term, int, hup] = &mut self.0;
        tokio::select! {
            _ = term.recv() => self.1[0],
            _ = int.recv() => self.1[1],
            _ = hup.recv() => self.1[2],
        }
    }
}

/// Serve the host: the configuration at `config_file`, else `NESTLET_CONFIG`, else the user's
/// `host.json`, else the defaults.
///
/// SIGTERM, SIGINT and SIGHUP end it: no new connection or machine start is accepted, every
/// machine is destroyed (a start in progress is cut short), and the call returns `Ok` once no
/// process of a machine is left. A second signal, or [`SHUTDOWN_BOUND`] passing, kills what is
/// left instead and returns an error.
pub async fn serve_host(config_file: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let signals = Terminations::new()?;
    let inherited = inherited_listener()?;
    // Only an activated host records its cause: a host started by hand prints it to its terminal.
    let record = inherited
        .as_ref()
        .and_then(|listener| listener.local_addr().ok())
        .and_then(|address| address.as_pathname().map(install::start_error_file));
    let result = serve(signals, inherited, config_file, record.as_deref()).await;
    if let (Err(error), Some(path)) = (&result, &record)
        && let Err(write) = install::write_start_error(path, &error.to_string())
    {
        eprintln!(
            "nestletd: cannot record the error in {}: {write}",
            path.display()
        );
    }
    result
}

async fn serve(
    mut signals: Terminations,
    inherited: Option<UnixListener>,
    config_file: Option<&Path>,
    record: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    install::check_engine()?;
    let config = Config::open(config_file)?;
    config.validate_host()?;
    // Under socket activation systemd owns the socket and its modes; `socket` is ignored.
    let socket = match inherited {
        Some(_) => None,
        None => {
            let socket = config.socket()?;
            if config.socket.is_none() {
                let dir = socket.parent().expect("a default socket has a directory");
                if install::is_system() {
                    // Clients check that root owns it; everyone must be able to reach the socket.
                    fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o755)
                        .create(dir)?;
                } else {
                    create_private_dir(dir)?;
                }
            }
            Some(socket)
        }
    };
    let host = Arc::new(config.host()?);
    let ttl = Duration::from_millis(config.lease_ms.into());
    let statistics = config.foreground_guest_statistics;
    let machines = config
        .into_service(host.clone(), ttl)?
        .with_foreground_guest_statistics(statistics);
    /// Image archive chunks are 1 MiB; the rest of the machines service sends far less.
    const MACHINES_MESSAGE_BYTES: usize = 2 * 1024 * 1024;
    let listener = match (inherited, socket) {
        (Some(listener), _) => listener,
        (None, socket) => bind(&socket.expect("a host without an inherited socket has a path"))?,
    };
    // This start succeeded: a cause left by an earlier one no longer applies.
    if let Some(path) = record
        && let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("nestletd: cannot remove {}: {error}", path.display());
    }
    // A connection that goes silent is dropped, which ends its owner streams.
    let (closing, closed) = tokio::sync::watch::channel(false);
    let (interval, timeout) = machines::keepalive(ttl);
    let server = tonic::transport::Server::builder()
        .http2_keepalive_interval(Some(interval))
        .http2_keepalive_timeout(Some(timeout))
        .add_service(
            machines::wire::machines_service_server::MachinesServiceServer::new(machines.clone())
                .max_decoding_message_size(MACHINES_MESSAGE_BYTES),
        )
        .serve_with_incoming_shutdown(
            admit(UnixListenerStream::new(listener), Admission::of_this_host()),
            async move {
                let _ = closed.clone().wait_for(|closing| *closing).await;
            },
        );
    let mut server = Box::pin(server);
    let mut timer = tokio::time::interval(machines::sweep(ttl));
    let signal = loop {
        tokio::select! {
            result = &mut server => return result.map_err(Into::into),
            signal = signals.next() => break signal,
            _ = timer.tick() => {
                let machines = machines.clone();
                let sweep = tokio::task::spawn_blocking(move || machines.expire());
                tokio::select! {
                    result = &mut server => return result.map_err(Into::into),
                    signal = signals.next() => break signal,
                    result = sweep => { result?; }
                }
            }
        }
    };
    eprintln!("nestletd: {signal}: refusing new work and ending the machines");
    // Stops accepting connections; the server keeps answering the ones it has until we leave,
    // so owners see their machines end.
    closing.send_replace(true);
    let abort = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let work = {
        let (machines, abort) = (machines.clone(), abort.clone());
        tokio::task::spawn_blocking(move || machines.shutdown(&abort))
    };
    tokio::pin!(work);
    let deadline = tokio::time::sleep(SHUTDOWN_BOUND);
    tokio::pin!(deadline);
    let (mut forced, mut served) = (None, false);
    let outcome = loop {
        tokio::select! {
            result = &mut work => break result.map_err(|error| error.to_string()).and_then(|r| r),
            _ = &mut server, if !served => served = true,
            signal = signals.next(), if forced.is_none() => {
                forced = Some(format!("{signal} received again"));
                eprintln!("nestletd: {signal} again: killing what is left");
                abort.store(true, std::sync::atomic::Ordering::SeqCst);
                deadline.as_mut().reset(tokio::time::Instant::now() + FORCE_WAIT);
            }
            _ = &mut deadline => {
                if forced.is_some() {
                    break Err("killed processes were not confirmed gone".into());
                }
                forced = Some(format!("shutdown took more than {}s", SHUTDOWN_BOUND.as_secs()));
                eprintln!("nestletd: {}: killing what is left", forced.as_ref().unwrap());
                abort.store(true, std::sync::atomic::Ordering::SeqCst);
                deadline.as_mut().reset(tokio::time::Instant::now() + FORCE_WAIT);
            }
        }
    };
    drop(server);
    drop(machines);
    match (outcome, forced) {
        (Ok(()), None) => {
            eprintln!("nestletd: every machine is destroyed or kept");
            Ok(())
        }
        (outcome, forced) => {
            let why = forced.or(outcome.err()).unwrap_or_default();
            eprintln!("nestletd: shutdown incomplete: {why}");
            Err(format!("shutdown incomplete: {why}").into())
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/host_grpc_launcher.rs"]
mod tests;
