//! The short consumer path: configure host assets once, prepare a local OCI
//! layout, start a workspace and run commands. Everything here composes the
//! building blocks in this crate and keeps their error and cleanup contracts.

use crate::{
    Backend, GuestOciError, GuestOciPreparation, MachineResources, NetworkConfig, Platform,
    ProxyConfig, QemuBackend, StartError, Workspace, WorkspaceConfig,
    guest_oci::prepare_cached_verified,
};
use nestlet_images::{InputLimits, MaterializeLimits, OciLimits, VerifiedOci};
use nestlet_vmm::sys::is_executable;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Explicit VM backend and optional executable overrides.
#[derive(Debug, Clone)]
pub enum BackendConfig {
    Qemu {
        qemu: Option<PathBuf>,
        qemu_img: Option<PathBuf>,
    },
    /// Virtualization.framework through a signed `nestlet-vz-helper`. Accepted
    /// only on macOS aarch64.
    Vz {
        /// Absolute path of the helper executable; the one next to this program when `None`.
        helper: Option<PathBuf>,
        guest: VzGuest,
    },
}

/// The one guest operating system a VZ backend runs.
#[derive(Debug, Clone)]
pub enum VzGuest {
    /// Linux aarch64, booted directly from a kernel and initramfs.
    Linux,
    /// macOS aarch64, booted from the sealed bundle in this absolute directory.
    MacOs { bundle: PathBuf },
}

/// Files and tools a [`Host`] needs. The five paths are required; each tool
/// override falls back to a search of `PATH` when `None`, and on macOS to the
/// tool next to this program.
#[derive(Debug, Clone)]
pub struct HostAssets {
    /// Linux kernel image of the controlled guest.
    pub kernel: PathBuf,
    /// Controlled guest initramfs, containing the agent and the preparation helper.
    pub initramfs: PathBuf,
    /// Read-only image the guest boots from, in the disk format of the backend.
    pub boot_image: PathBuf,
    /// Trusted standalone image of the same format holding an empty ext4 filesystem.
    pub blank_disk: PathBuf,
    /// Firmware that starts the kernel; the QEMU default when `None`.
    pub firmware: Option<PathBuf>,
    /// Existing private directory for the shared image cache. It must not be modified
    /// by others. The host keeps its instance directories in `.run` inside it, so a
    /// disk prepared there is published without crossing file systems whatever
    /// `TMPDIR` is.
    pub cache_dir: PathBuf,
    /// Backend selection and tool overrides.
    pub backend: BackendConfig,
    /// `mkfs.ext4`, looked up like the other tools when `None`.
    pub mkfs_ext4: Option<PathBuf>,
}

impl HostAssets {
    /// Assets with an explicit backend; unset tool overrides resolve from `PATH`.
    pub fn new(
        kernel: impl Into<PathBuf>,
        initramfs: impl Into<PathBuf>,
        boot_image: impl Into<PathBuf>,
        blank_disk: impl Into<PathBuf>,
        cache_dir: impl Into<PathBuf>,
        backend: BackendConfig,
    ) -> Self {
        Self {
            kernel: kernel.into(),
            initramfs: initramfs.into(),
            boot_image: boot_image.into(),
            blank_disk: blank_disk.into(),
            firmware: None,
            cache_dir: cache_dir.into(),
            backend,
            mkfs_ext4: None,
        }
    }
}

/// Verified host assets with resolved tools. Creating it starts nothing.
///
/// Defaults are those of the building blocks: default OCI, extraction and input
/// limits, a 60 s startup deadline, a 10 s shutdown deadline and a 10 minute
/// deadline for the guest preparation helper. Use the building blocks directly
/// to change them. This is not a sandbox and approves no security property.
#[derive(Debug)]
pub struct Host {
    kernel: PathBuf,
    initramfs: PathBuf,
    boot_image: PathBuf,
    blank_disk: PathBuf,
    firmware: Option<PathBuf>,
    cache_dir: PathBuf,
    /// Where machines that prepare images, or run without a store, keep their files.
    run_root: PathBuf,
    backend: Arc<dyn Backend>,
    platform: Platform,
    mkfs_ext4: PathBuf,
}

/// Debug builds (the integration tests) can run Linux guests on nestlet-net, the network program
/// of the other systems. Release builds ignore the variable.
#[cfg(target_os = "linux")]
pub(crate) fn with_test_network(backend: QemuBackend) -> QemuBackend {
    #[cfg(debug_assertions)]
    if let Some(helper) = std::env::var_os("NESTLET_TEST_NETWORK_HELPER") {
        return backend.with_nestlet_net(helper.into());
    }
    backend
}

/// Resolve the configured backend for a host of `os` and `arch` (the values of
/// `std::env::consts`), failing before anything is created.
fn resolve_backend(backend: BackendConfig, os: &str, arch: &str) -> io::Result<Arc<dyn Backend>> {
    Ok(match backend {
        BackendConfig::Qemu { qemu, qemu_img } => {
            // A QEMU the user chose knows where its own files are.
            #[cfg(windows)]
            let data_dir = match &qemu {
                Some(_) => None,
                None => Some(crate::install::qemu_data()?),
            };
            let backend = QemuBackend::new(
                tool("qemu-system-x86_64", qemu)?,
                tool("qemu-img", qemu_img)?,
            );
            // passt is optional: without it a machine has no user-mode network.
            #[cfg(target_os = "linux")]
            let backend = match tool("passt", None) {
                Ok(passt) if crate::install::is_system() => backend
                    .with_passt(passt)
                    .with_passt_dir(crate::install::private_passt_dir()?),
                Ok(passt) => backend.with_passt(passt),
                Err(_) => backend,
            };
            #[cfg(target_os = "linux")]
            let backend = with_test_network(backend);
            #[cfg(windows)]
            let backend = {
                let backend = backend.with_nestlet_net(tool("nestlet-net", None)?);
                match data_dir {
                    Some(dir) => backend.with_data_dir(dir),
                    None => backend,
                }
            };
            Arc::new(backend)
        }
        BackendConfig::Vz { helper, guest } => {
            #[cfg(unix)]
            if (os, arch) == ("macos", "aarch64") {
                return vz_backend(helper, guest);
            }
            #[cfg(windows)]
            let _ = (helper, guest);
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the vz backend needs a macOS aarch64 host, not {os} {arch}"),
            ));
        }
    })
}

#[cfg(unix)]
fn vz_backend(helper: Option<PathBuf>, guest: VzGuest) -> io::Result<Arc<dyn Backend>> {
    use crate::VzBackend;
    let helper = match helper {
        Some(helper) => helper,
        None => tool("nestlet-vz-helper", None)?,
    };
    if !helper.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("vz helper {} must be an absolute path", helper.display()),
        ));
    }
    expect("vz helper", &helper, is_executable, "an executable file")?;
    let VzGuest::MacOs { bundle } = guest else {
        let backend = VzBackend::new(helper);
        // Without it a machine has no user-mode network.
        return Ok(Arc::new(match tool("nestlet-net", None) {
            Ok(network) => backend.with_nestlet_net(network),
            Err(_) => backend,
        }));
    };
    if !bundle.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "vz macOS bundle {} must be an absolute path",
                bundle.display()
            ),
        ));
    }
    expect(
        "vz macOS bundle",
        &bundle,
        fs::Metadata::is_dir,
        "a directory",
    )?;
    Ok(Arc::new(VzBackend::macos(helper, bundle)))
}

/// The single guest platform a backend declares. A host cannot choose between
/// several, so a backend declaring none or more than one is rejected.
fn guest_platform(backend: &dyn Backend) -> io::Result<Platform> {
    match backend.capabilities().platforms {
        [platform] => Ok(*platform),
        platforms => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "backend {} declares {} guest platforms; exactly one is required",
                backend.name(),
                platforms.len()
            ),
        )),
    }
}

impl Host {
    /// Prepared image disks, below the data directory of an embedded runtime.
    #[cfg(target_os = "linux")]
    pub(crate) const PREPARED: &str = "prepared";

    #[cfg(target_os = "linux")]
    pub(crate) fn new_embedded(
        storage: &crate::RuntimeStorage,
        engine: &crate::VerifiedEngine,
        backend: Arc<dyn Backend>,
        engine_root: &Path,
    ) -> io::Result<Self> {
        let guest = storage.session().join("guest");
        storage.create_dir_all(&guest)?;
        storage.create_dir_all(Path::new(Self::PREPARED))?;
        for name in ["boot.qcow2", "blank.qcow2"] {
            storage.copy_engine_asset(engine, &format!("guest/{name}"), &guest.join(name))?;
        }
        Ok(Self {
            platform: guest_platform(backend.as_ref())?,
            backend,
            kernel: engine_root.join("guest/kernel"),
            initramfs: engine_root.join("guest/initramfs.cpio.gz"),
            boot_image: storage.logical_path(&guest.join("boot.qcow2"))?,
            blank_disk: storage.logical_path(&guest.join("blank.qcow2"))?,
            firmware: Some(
                engine_root
                    .join("guest")
                    .join(crate::install::DIRECT_FIRMWARE),
            ),
            cache_dir: storage.logical_path(Path::new(Self::PREPARED))?,
            run_root: storage.logical_path(&storage.session().join("run"))?,
            mkfs_ext4: engine_root.join("bin/mkfs.ext4"),
        })
    }

    /// Check every asset and resolve every tool before anything is created.
    ///
    /// Fails with [`io::ErrorKind::NotFound`] or [`io::ErrorKind::InvalidInput`]
    /// and a message that names the offending item.
    pub fn new(assets: HostAssets) -> io::Result<Self> {
        let HostAssets {
            kernel,
            initramfs,
            boot_image,
            blank_disk,
            firmware,
            cache_dir,
            backend,
            mkfs_ext4,
        } = assets;
        for (item, path) in [
            ("kernel", &kernel),
            ("initramfs", &initramfs),
            ("boot image", &boot_image),
            ("blank disk", &blank_disk),
        ] {
            expect(item, path, |m| m.is_file(), "a regular file")?;
        }
        if let Some(path) = &firmware {
            expect("firmware", path, |m| m.is_file(), "a regular file")?;
        }
        expect("cache directory", &cache_dir, |m| m.is_dir(), "a directory")?;
        let backend = resolve_backend(backend, env::consts::OS, env::consts::ARCH)?;
        Ok(Self {
            platform: guest_platform(backend.as_ref())?,
            backend,
            mkfs_ext4: tool(MKFS_EXT4, mkfs_ext4)?,
            kernel,
            initramfs,
            boot_image,
            blank_disk,
            firmware,
            run_root: cache_dir.join(".run"),
            cache_dir,
        })
    }

    pub(crate) fn backend(&self) -> &Arc<dyn Backend> {
        &self.backend
    }

    #[cfg(unix)]
    pub(crate) fn boot_image(&self) -> &Path {
        &self.boot_image
    }

    /// Prepare a local OCI layout into the shared cache and verify it.
    ///
    /// A hit reuses the cached disk after checking it; a miss boots the
    /// preparation guest and publishes the result. Errors, retained resources and
    /// cleanup retry are those of [`crate::prepare_cached_guest_oci`]. The
    /// layout is read once, from a private copy; it is never modified.
    pub fn prepare(&self, layout: &Path) -> Result<PreparedImage, GuestOciError> {
        if self.platform.boot_kind() == nestlet_vmm::BootKind::MacOs {
            return Err(crate::guest_oci::rejected(format!(
                "backend {} does not support OCI images for {} guests",
                self.backend.name(),
                self.platform
            )));
        }
        let (disk, image) = prepare_cached_verified(self.workspace_config(), self.request(layout))?;
        Ok(PreparedImage { disk, image })
    }

    /// Start an offline workspace from a prepared image, ready to run commands.
    ///
    /// Equivalent to [`Self::start_with`] with default options.
    pub fn start(&self, image: &PreparedImage) -> Result<Workspace, StartError> {
        self.start_with(image, StartOptions::default())
    }

    /// Start a workspace with explicit network and proxy settings.
    ///
    /// Boots the guest, waits for readiness and negotiates control. If any step
    /// fails the failure carries the same retained workspace and cleanup details
    /// as [`Workspace::start_with_workspace_disk`]: stop `pending` to retry.
    pub fn start_with(
        &self,
        image: &PreparedImage,
        options: StartOptions,
    ) -> Result<Workspace, StartError> {
        let config = WorkspaceConfig {
            network: options.network,
            proxy: options.proxy,
            ..self.workspace_config()
        };
        start_workspace(config, image.disk())
    }

    pub(crate) fn request<'a>(&'a self, layout: &'a Path) -> GuestOciPreparation<'a> {
        GuestOciPreparation {
            layout,
            output_base: &self.blank_disk,
            destination: &self.cache_dir,
            mkfs_ext4: &self.mkfs_ext4,
            input_limits: InputLimits::default(),
            oci_limits: OciLimits::default(),
            materialize_limits: MaterializeLimits::default(),
            execution_timeout: Duration::from_secs(600),
        }
    }

    pub(crate) fn workspace_config(&self) -> WorkspaceConfig {
        WorkspaceConfig {
            filesystems: Vec::new(),
            backend: self.backend.clone(),
            platform: self.platform,
            resources: MachineResources::default(),
            kernel: self.kernel.clone(),
            initramfs: self.initramfs.clone(),
            firmware: self.firmware.clone(),
            base_image: self.boot_image.clone(),
            run_root: Some(self.run_root.clone()),
            network: None,
            proxy: None,
            startup_timeout: Duration::from_secs(60),
            shutdown_timeout: Duration::from_secs(10),
        }
    }
}

/// Optional network and proxy settings for [`Host::start_with`]. The default is
/// an offline guest, as in [`Host::start`].
#[derive(Clone, Default)]
pub struct StartOptions {
    /// User-mode networking with its fixed host forwards.
    pub network: Option<NetworkConfig>,
    /// Proxy settings offered only to commands that opt in.
    pub proxy: Option<ProxyConfig>,
}

/// Boot with a workspace disk and negotiate control, stopping the guest again
/// if control cannot be established.
pub(crate) fn start_workspace(
    config: WorkspaceConfig,
    disk: &Path,
) -> Result<Workspace, StartError> {
    let timeout = config.startup_timeout;
    let mut workspace = Workspace::start_with_workspace_disk(config, disk)?;
    match workspace.enable_control(timeout) {
        Ok(()) => Ok(workspace),
        Err(cause) => {
            let stopped = workspace.stop();
            Err(control_failure(cause, stopped, workspace))
        }
    }
}

/// Build the failure for a workspace that booted but did not negotiate control,
/// keeping it for another stop attempt if the first stop failed.
fn control_failure(cause: io::Error, stopped: io::Result<()>, workspace: Workspace) -> StartError {
    let (cleanup, pending) = match stopped {
        Ok(()) => (None, None),
        Err(e) => (Some(e.to_string()), Some(Box::new(workspace))),
    };
    StartError {
        cause: format!("enable guest control: {cause}"),
        cleanup,
        pending,
        preparation: None,
        network_unavailable: false,
    }
}

/// A verified image prepared as a shared, read-only workspace disk.
#[derive(Debug)]
pub struct PreparedImage {
    disk: PathBuf,
    image: VerifiedOci,
}

impl PreparedImage {
    /// Cached disk that the image's workspaces start from. Do not modify or remove
    /// it while any workspace uses it.
    pub fn disk(&self) -> &Path {
        &self.disk
    }

    /// Digest of the selected manifest.
    pub fn manifest_digest(&self) -> &str {
        &self.image.manifest_digest
    }

    /// Verified image configuration JSON; never executed by Nestlet.
    pub fn config(&self) -> &serde_json::Value {
        &self.image.config
    }

    /// The image's declared command: `Entrypoint` followed by `Cmd`.
    ///
    /// Returns `None` when both are absent or empty, and also when either is not
    /// an array of strings, rather than guessing. It only reports the data:
    /// preparing or starting never runs it, so pass it to a run explicitly.
    pub fn default_argv(&self) -> Option<Vec<String>> {
        default_argv(&self.image.config)
    }
}

pub(crate) fn default_argv(config: &serde_json::Value) -> Option<Vec<String>> {
    let section = config.get("config");
    let mut argv = Vec::new();
    for key in ["Entrypoint", "Cmd"] {
        match section.and_then(|c| c.get(key)) {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::Array(items)) => {
                for item in items {
                    argv.push(item.as_str()?.to_owned());
                }
            }
            Some(_) => return None,
        }
    }
    (!argv.is_empty()).then_some(argv)
}

fn expect(
    item: &str,
    path: &Path,
    kind: impl Fn(&fs::Metadata) -> bool,
    wanted: &str,
) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(m) if kind(&m) => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{item} {} is not {wanted}", path.display()),
        )),
        Err(e) => Err(io::Error::new(
            e.kind(),
            format!("{item} {}: {e}", path.display()),
        )),
    }
}

/// The archives of macOS and Windows have the program under its own name, as it comes from its
/// build.
const MKFS_EXT4: &str = if cfg!(target_os = "linux") {
    "mkfs.ext4"
} else {
    "mke2fs"
};

#[cfg(target_os = "linux")]
const SBIN: &[&str] = &["/usr/sbin", "/sbin"];
/// Tools that distributions install in sbin: those of `e2fsprogs`, and passt.
#[cfg(target_os = "linux")]
const SBIN_TOOLS: &[&str] = &["mkfs.ext4", "debugfs", "passt"];
/// Where distributions install virtiofsd, outside every `PATH`: Debian and Fedora, then Arch.
#[cfg(target_os = "linux")]
const VIRTIOFSD_DIRS: &[&str] = &["/usr/libexec", "/usr/lib"];

/// The first executable `name` in the `path` directories, then in `extra`.
#[cfg(any(test, target_os = "linux"))]
fn find_executable(name: &str, path: Option<&std::ffi::OsStr>, extra: &[&str]) -> Option<PathBuf> {
    path.into_iter()
        .flat_map(|paths| env::split_paths(paths).collect::<Vec<_>>())
        .chain(extra.iter().map(PathBuf::from))
        .map(|dir| dir.join(name))
        .find(|candidate| fs::metadata(candidate).is_ok_and(|m| is_executable(&m)))
}

/// Use `given` when present, else the first executable `name` on `PATH`; `mkfs.ext4`, `debugfs`
/// and `passt` are then also looked up in `/usr/sbin` and `/sbin`, which a regular user's
/// `PATH` (Debian's) omits, and `virtiofsd` in [`VIRTIOFSD_DIRS`]. macOS and Windows take it from
/// the archive this program came in, never from `PATH`.
pub(crate) fn tool(name: &str, given: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(path) = given {
        expect(name, &path, is_executable, "an executable file")?;
        return Ok(path);
    }
    // An engine is complete or refused (`install::check_engine`): nothing is taken from outside it.
    if let Some(engine) = crate::install::engine() {
        let path = engine
            .join("bin")
            .join(format!("{name}{}", env::consts::EXE_SUFFIX));
        expect(name, &path, is_executable, "an executable file")?;
        return Ok(path);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let path = crate::install::beside(name)?;
        expect(name, &path, is_executable, "an executable file")?;
        Ok(path)
    }
    #[cfg(target_os = "linux")]
    {
        let extra = if name == "virtiofsd" {
            VIRTIOFSD_DIRS
        } else if SBIN_TOOLS.contains(&name) {
            SBIN
        } else {
            &[]
        };
        find_executable(name, env::var_os("PATH").as_deref(), extra).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "{name} not found on PATH (or /usr/sbin, /sbin for e2fsprogs tools and passt, /usr/libexec, /usr/lib for virtiofsd); install its package (`e2fsprogs` for mkfs.ext4 and debugfs, QEMU for qemu-*, `passt`, `virtiofsd`; run `nestlet daemon install` to check) or set its path in host.json"
                ),
            )
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/host.rs"]
mod tests;
