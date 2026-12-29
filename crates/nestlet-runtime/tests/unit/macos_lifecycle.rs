use crate::macos_bundle::{self, AUXILIARY_STORAGE_FILE, DISK_FILE, HARDWARE_MODEL_FILE};
use crate::{
    Backend, BootKind, Capabilities, DiskStore, ImageError, MacOsInstance, MacOsWorkspaceConfig,
    Machine, MachineResources, MachineSpec, Platform, QemuBackend, Workspace,
};
use nestlet_protocol::READY;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// What the fake backend's launch does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Launch {
    /// The guest reports readiness.
    Ready,
    Fail,
}

/// What a launch was asked to start.
#[derive(Clone, Debug)]
pub(crate) struct Launched {
    pub(crate) platform: Platform,
    pub(crate) hardware_model: PathBuf,
    pub(crate) auxiliary_storage: PathBuf,
    pub(crate) machine_identifier: PathBuf,
    pub(crate) disks: Vec<PathBuf>,
    pub(crate) network: bool,
}

/// A backend that runs macOS guests without a hypervisor: it copies the bundle files as
/// its "clones" and, when asked to, plays the guest agent writing the readiness message.
#[derive(Debug)]
pub(crate) struct FakeMac {
    disks: QemuBackend,
    pub(crate) bundle: Option<PathBuf>,
    pub(crate) launch: Launch,
    pub(crate) clone_fails: bool,
    pub(crate) prepared: AtomicUsize,
    /// Every instance directory preparation was asked to fill.
    pub(crate) directories: Mutex<Vec<PathBuf>>,
    pub(crate) launched: Mutex<Vec<Launched>>,
}

impl FakeMac {
    pub(crate) fn new(bundle: Option<PathBuf>, launch: Launch) -> Self {
        Self {
            disks: QemuBackend::new("/nonexistent/qemu".into(), "/nonexistent/img".into()),
            bundle,
            launch,
            clone_fails: false,
            prepared: AtomicUsize::new(0),
            directories: Mutex::new(Vec::new()),
            launched: Mutex::new(Vec::new()),
        }
    }
}

impl Backend for FakeMac {
    fn name(&self) -> &str {
        "fake-mac"
    }
    fn capabilities(&self) -> Capabilities<'_> {
        Capabilities {
            platforms: &[Platform::MACOS_AARCH64],
            boots: &[BootKind::MacOs],
            console: None,
            user_network: None,
            bridge_network: false,
        }
    }
    fn disks(&self) -> &dyn DiskStore {
        &self.disks
    }
    fn macos_bundle(&self) -> Option<&Path> {
        self.bundle.as_deref()
    }
    fn prepare_macos_instance(
        &self,
        bundle: &macos_bundle::Bundle,
        directory: &Path,
    ) -> Result<MacOsInstance, ImageError> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        self.directories.lock().unwrap().push(directory.to_owned());
        let instance = MacOsInstance {
            disk: directory.join(DISK_FILE),
            auxiliary_storage: directory.join(AUXILIARY_STORAGE_FILE),
            machine_identifier: directory.join("machine-id.bin"),
        };
        let fail = |stage, path: &Path, source| ImageError {
            stage,
            path: path.to_owned(),
            source,
            child: None,
            cleanup: None,
        };
        if self.clone_fails {
            return Err(fail(
                "clone macOS disk",
                &instance.disk,
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "volume does not support cloning",
                ),
            ));
        }
        fs::copy(bundle.disk(), &instance.disk)
            .map_err(|e| fail("clone macOS disk", &instance.disk, e))?;
        fs::copy(bundle.auxiliary_storage(), &instance.auxiliary_storage).map_err(|e| {
            fail(
                "clone macOS auxiliary storage",
                &instance.auxiliary_storage,
                e,
            )
        })?;
        Ok(instance)
    }
    fn launch(
        &self,
        spec: &MachineSpec<'_>,
        socket: &Path,
        _timeout: std::time::Duration,
    ) -> io::Result<Box<dyn Machine>> {
        let nestlet_vmm::Boot::MacOs(boot) = &spec.boot else {
            return Err(io::Error::other("not a macOS boot description"));
        };
        self.launched.lock().unwrap().push(Launched {
            platform: spec.platform,
            hardware_model: boot.hardware_model.to_owned(),
            auxiliary_storage: boot.auxiliary_storage.to_owned(),
            machine_identifier: boot.machine_identifier.to_owned(),
            disks: spec.disks.iter().map(|d| d.path.to_owned()).collect(),
            network: spec.network.is_some(),
        });
        if self.launch == Launch::Fail {
            return Err(io::Error::other("deliberate launch failure"));
        }
        let mut stream = UnixStream::connect(socket)?;
        stream.write_all(READY)?;
        Ok(Box::new(FakeMachine {
            _stream: stream,
            stopped: AtomicBool::new(false),
        }))
    }
}

#[derive(Debug)]
struct FakeMachine {
    _stream: UnixStream,
    stopped: AtomicBool,
}

impl Machine for FakeMachine {
    fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(self
            .stopped
            .load(Ordering::SeqCst)
            .then(|| ExitStatus::from_raw(0)))
    }
    fn terminate(&mut self) -> io::Result<()> {
        self.stopped.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn diagnostics(&self, _: bool) -> String {
        String::new()
    }
    fn guest_network_failed(&self) -> bool {
        false
    }
}

pub(crate) struct Fixture(pub(crate) PathBuf);

impl Fixture {
    /// A sealed bundle in a fresh directory.
    pub(crate) fn sealed() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nestlet-macos-lifecycle-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(DISK_FILE), vec![1u8; 1024]).unwrap();
        fs::write(dir.join(AUXILIARY_STORAGE_FILE), b"aux").unwrap();
        fs::write(dir.join(HARDWARE_MODEL_FILE), b"hardware").unwrap();
        let digest = |name: &str| {
            Sha256::digest(fs::read(dir.join(name)).unwrap())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::json!({
                "version": 1,
                "files": {
                    DISK_FILE: digest(DISK_FILE),
                    AUXILIARY_STORAGE_FILE: digest(AUXILIARY_STORAGE_FILE),
                    HARDWARE_MODEL_FILE: digest(HARDWARE_MODEL_FILE),
                },
            })
            .to_string(),
        )
        .unwrap();
        Self(dir)
    }

    fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(backend: Arc<dyn Backend>) -> MacOsWorkspaceConfig {
    MacOsWorkspaceConfig {
        backend,
        resources: MachineResources {
            cpus: 4,
            memory_mib: 8192,
        },
        startup_timeout: Duration::from_secs(5),
        shutdown_timeout: Duration::from_secs(5),
    }
}

impl FakeMac {
    /// Instance directories that still exist.
    fn leftovers(&self) -> usize {
        self.directories
            .lock()
            .unwrap()
            .iter()
            .filter(|directory| directory.exists())
            .count()
    }
}

#[test]
fn a_macos_workspace_boots_clones_of_a_verified_bundle_and_leaves_it_alone() {
    let bundle = Fixture::sealed();
    let before = bundle.snapshot();
    let backend = Arc::new(FakeMac::new(Some(bundle.0.clone()), Launch::Ready));
    let mut workspace = Workspace::start_macos(config(backend.clone())).unwrap();
    let directory = workspace.directory().to_owned();
    assert!(workspace.is_running().unwrap());
    assert!(directory.is_dir());

    let launched = backend.launched.lock().unwrap().clone();
    assert_eq!(launched.len(), 1);
    let launch = &launched[0];
    assert_eq!(launch.platform, Platform::MACOS_AARCH64);
    assert_eq!(launch.hardware_model, bundle.0.join(HARDWARE_MODEL_FILE));
    assert_eq!(
        launch.auxiliary_storage,
        directory.join(AUXILIARY_STORAGE_FILE)
    );
    assert_eq!(launch.machine_identifier, directory.join("machine-id.bin"));
    assert_eq!(launch.disks, [directory.join(DISK_FILE)]);
    assert!(!launch.network);
    assert_eq!(
        fs::read(directory.join(DISK_FILE)).unwrap(),
        vec![1u8; 1024]
    );

    // Writes to the instance never reach the bundle.
    fs::write(directory.join(DISK_FILE), b"changed").unwrap();
    workspace.stop().unwrap();
    assert!(!directory.exists());
    assert!(!workspace.is_running().unwrap());
    assert_eq!(bundle.snapshot(), before);
    macos_bundle::verify(&bundle.0).unwrap();
}

#[test]
fn a_bundle_that_fails_verification_creates_nothing() {
    for damage in ["modify", "remove", "extra"] {
        let bundle = Fixture::sealed();
        match damage {
            "modify" => fs::write(bundle.0.join(AUXILIARY_STORAGE_FILE), b"tampered").unwrap(),
            "remove" => fs::remove_file(bundle.0.join(HARDWARE_MODEL_FILE)).unwrap(),
            _ => fs::write(bundle.0.join("extra.bin"), b"x").unwrap(),
        }
        let backend = Arc::new(FakeMac::new(Some(bundle.0.clone()), Launch::Ready));
        let error = Workspace::start_macos(config(backend.clone())).unwrap_err();
        assert!(error.cause.contains("verify macOS bundle"), "{error}");
        assert!(error.preparation.is_none() && error.pending.is_none());
        assert_eq!(backend.prepared.load(Ordering::SeqCst), 0);
        assert!(backend.launched.lock().unwrap().is_empty());
        assert_eq!(backend.leftovers(), 0);
    }
}

#[test]
fn unsupported_requests_are_refused_before_the_bundle_is_read() {
    let bundle = Fixture::sealed();
    // A bundle that would fail verification proves it is never read.
    fs::write(bundle.0.join(DISK_FILE), b"tampered").unwrap();

    let backend = Arc::new(FakeMac::new(Some(bundle.0.clone()), Launch::Ready));
    let mut zero = config(backend.clone());
    zero.resources.cpus = 0;
    let error = Workspace::start_macos(zero).unwrap_err();
    assert!(error.cause.contains("invalid machine resources"), "{error}");

    let error =
        Workspace::start_macos(config(Arc::new(FakeMac::new(None, Launch::Ready)))).unwrap_err();
    assert!(error.cause.contains("has no macOS bundle"), "{error}");

    let linux = Arc::new(crate::lifecycle_tests::AlternateBackend::new(
        QemuBackend::new("/nonexistent/qemu".into(), "/nonexistent/img".into()),
        false,
    ));
    let error = Workspace::start_macos(config(linux)).unwrap_err();
    assert!(
        error
            .cause
            .contains("does not support platform macos/aarch64"),
        "{error}"
    );
    assert_eq!(backend.prepared.load(Ordering::SeqCst), 0);
}

#[test]
fn a_failed_clone_or_launch_leaves_no_instance_directory() {
    let bundle = Fixture::sealed();
    let mut clone = FakeMac::new(Some(bundle.0.clone()), Launch::Ready);
    clone.clone_fails = true;
    let clone = Arc::new(clone);
    let error = Workspace::start_macos(config(clone.clone())).unwrap_err();
    assert!(error.cause.contains("preparation"), "{error}");
    assert!(
        error.cause.contains("volume does not support cloning"),
        "{error}"
    );
    assert!(error.preparation.is_some() && error.pending.is_none());
    assert_eq!(clone.leftovers(), 0);

    let backend = Arc::new(FakeMac::new(Some(bundle.0.clone()), Launch::Fail));
    let error = Workspace::start_macos(config(backend.clone())).unwrap_err();
    assert!(error.cause.contains("launch fake-mac"), "{error}");
    assert!(error.cleanup.is_none() && error.pending.is_none());
    assert_eq!(backend.launched.lock().unwrap().len(), 1);
    assert_eq!(backend.leftovers(), 0);
    macos_bundle::verify(&bundle.0).unwrap();
}

#[test]
fn two_instances_of_one_bundle_are_distinct_machines_with_their_own_files() {
    let bundle = Fixture::sealed();
    let backend = Arc::new(FakeMac::new(Some(bundle.0.clone()), Launch::Ready));
    let mut first = Workspace::start_macos(config(backend.clone())).unwrap();
    let mut second = Workspace::start_macos(config(backend.clone())).unwrap();
    let launched = backend.launched.lock().unwrap().clone();
    assert_ne!(
        launched[0].machine_identifier,
        launched[1].machine_identifier
    );
    assert_ne!(launched[0].disks, launched[1].disks);
    fs::write(&launched[0].disks[0], b"first only").unwrap();
    assert_eq!(fs::read(&launched[1].disks[0]).unwrap(), vec![1u8; 1024]);
    first.stop().unwrap();
    assert!(second.is_running().unwrap());
    second.stop().unwrap();
    assert_eq!(backend.leftovers(), 0);
}

#[test]
fn a_macos_platform_cannot_use_networks_workspace_disks_or_the_linux_start() {
    let bundle = Fixture::sealed();
    let backend = Arc::new(FakeMac::new(Some(bundle.0.clone()), Launch::Ready));
    let linux_config = |network: bool| crate::WorkspaceConfig {
        filesystems: Vec::new(),
        run_root: None,
        backend: backend.clone(),
        platform: Platform::MACOS_AARCH64,
        resources: MachineResources::default(),
        kernel: "/nonexistent/kernel".into(),
        initramfs: "/nonexistent/initramfs".into(),
        firmware: None,
        base_image: "/nonexistent/base".into(),
        network: network.then(crate::NetworkConfig::default),
        proxy: None,
        startup_timeout: Duration::from_secs(5),
        shutdown_timeout: Duration::from_secs(5),
    };
    let error = Workspace::start(linux_config(true)).unwrap_err();
    assert!(
        error
            .cause
            .contains("fake-mac does not support user networking"),
        "{}",
        error.cause
    );
    let error =
        Workspace::start_with_workspace_disk(linux_config(false), Path::new("/nonexistent/disk"))
            .unwrap_err();
    assert!(
        error
            .cause
            .contains("workspace disks or OCI images for macos/aarch64 guests"),
        "{}",
        error.cause
    );
    let error = Workspace::start(linux_config(false)).unwrap_err();
    assert!(
        error.cause.contains("only through Workspace::start_macos"),
        "{}",
        error.cause
    );
    assert!(error.preparation.is_none() && error.pending.is_none());
    assert_eq!(backend.prepared.load(Ordering::SeqCst), 0);
    assert!(backend.launched.lock().unwrap().is_empty());
}
