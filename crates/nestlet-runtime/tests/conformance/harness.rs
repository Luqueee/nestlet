use nestlet_runtime::{
    Backend, BackendConfig, Capabilities, DiskStore, MacOsWorkspaceConfig, Machine,
    MachineResources, MachineSpec, Platform, QemuBackend, WorkspaceConfig,
};
#[cfg(unix)]
use nestlet_runtime::{VzBackend, VzGuest};
use std::env;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

pub(crate) use crate::registry::executable;

pub(crate) fn sha256(path: &Path) -> Vec<u8> {
    let output = Command::new(executable("sha256sum"))
        .arg(path)
        .output()
        .expect("run sha256sum");
    assert!(
        output.status.success(),
        "{}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

/// A real backend and the guest fixture it boots.
struct RealFixture {
    host_backend: BackendConfig,
    /// `qemu-img`, to convert between raw and qcow2 disks. Backends whose disks are
    /// raw need no conversion.
    images: Option<PathBuf>,
    /// File names in the fixture directory.
    kernel: &'static str,
    base_image: &'static str,
}

impl RealFixture {
    const CAPABILITIES: &[Capability] = &[
        Capability::GuestControl,
        Capability::WorkspaceDisk,
        Capability::LinuxOci,
    ];
}

pub(crate) struct Harness {
    backend: Arc<dyn Backend>,
    platform: Platform,
    fixture: Option<RealFixture>,
    /// The sealed bundle of a macOS guest, which has no Linux fixture.
    macos_bundle: Option<PathBuf>,
}

impl Harness {
    pub(crate) fn selected() -> Self {
        let host_backend = crate::registry::selected_backend();
        match &host_backend {
            BackendConfig::Qemu { qemu, qemu_img } => {
                let system = qemu.clone().expect("resolved QEMU executable");
                let images = qemu_img.clone().expect("resolved QEMU image utility");
                let backend = QemuBackend::new(system, images.clone());
                let backend = match std::env::var_os("NESTLET_TEST_NETWORK_HELPER") {
                    Some(helper) => backend.with_nestlet_net(helper.into()),
                    // passt serves the user-mode network: required, so no network case skips.
                    #[cfg(target_os = "linux")]
                    None => backend.with_passt(crate::registry::executable("passt")),
                    #[cfg(not(target_os = "linux"))]
                    None => backend,
                };
                Self {
                    backend: Arc::new(backend),
                    platform: Platform::LINUX_X86_64,
                    fixture: Some(RealFixture {
                        images: Some(images),
                        kernel: "bzImage",
                        base_image: "base.qcow2",
                        host_backend,
                    }),
                    macos_bundle: None,
                }
            }
            BackendConfig::Vz { helper: None, .. } => panic!("the registry names the helper"),
            #[cfg(windows)]
            BackendConfig::Vz { .. } => panic!("the registry refuses it"),
            #[cfg(unix)]
            BackendConfig::Vz {
                helper: Some(helper),
                guest: VzGuest::Linux,
            } => Self {
                backend: Arc::new(match std::env::var_os("NESTLET_TEST_NETWORK_HELPER") {
                    Some(network) => {
                        VzBackend::new(helper.clone()).with_nestlet_net(network.into())
                    }
                    None => VzBackend::new(helper.clone()),
                }),
                platform: Platform::LINUX_AARCH64,
                fixture: Some(RealFixture {
                    images: None,
                    kernel: "Image",
                    base_image: "base.raw",
                    host_backend,
                }),
                macos_bundle: None,
            },
            #[cfg(unix)]
            BackendConfig::Vz {
                helper: Some(helper),
                guest: VzGuest::MacOs { bundle },
            } => Self {
                backend: Arc::new(VzBackend::macos(helper.clone(), bundle.clone())),
                platform: Platform::MACOS_AARCH64,
                fixture: None,
                macos_bundle: Some(bundle.clone()),
            },
        }
    }

    pub(crate) fn scripted(backend: Arc<dyn Backend>, platform: Platform) -> Self {
        Self {
            backend,
            platform,
            fixture: None,
            macos_bundle: None,
        }
    }

    pub(crate) fn backend(&self) -> Arc<dyn Backend> {
        Arc::clone(&self.backend)
    }
    pub(crate) fn platform(&self) -> Platform {
        self.platform
    }

    pub(crate) fn workspace(&self, fixture: &Path) -> WorkspaceConfig {
        WorkspaceConfig {
            filesystems: Vec::new(),
            run_root: None,
            backend: self.backend(),
            platform: self.platform(),
            resources: MachineResources::default(),
            kernel: self.kernel(fixture),
            initramfs: fixture.join("initramfs.cpio.gz"),
            firmware: None,
            base_image: self.base_image(fixture),
            network: None,
            proxy: None,
            startup_timeout: Duration::from_secs(60),
            shutdown_timeout: Duration::from_secs(10),
        }
    }

    /// The sealed bundle of the selected macOS guest.
    pub(crate) fn macos_bundle(&self) -> PathBuf {
        self.macos_bundle
            .clone()
            .expect("requires the macOS guest: set NESTLET_VZ_MACOS_BUNDLE")
    }

    /// A macOS guest of 4 CPUs and 8 GiB, which the recorded guest build accepts.
    pub(crate) fn macos_config(&self) -> MacOsWorkspaceConfig {
        MacOsWorkspaceConfig {
            backend: self.backend(),
            resources: MachineResources {
                cpus: 4,
                memory_mib: 8192,
            },
            startup_timeout: Duration::from_secs(180),
            shutdown_timeout: Duration::from_secs(15),
        }
    }

    pub(crate) fn is_macos(&self) -> bool {
        self.macos_bundle.is_some()
    }

    pub(crate) fn kernel(&self, fixture: &Path) -> PathBuf {
        fixture.join(self.fixture.as_ref().map_or("bzImage", |f| f.kernel))
    }

    pub(crate) fn base_image(&self, fixture: &Path) -> PathBuf {
        fixture.join(self.fixture.as_ref().map_or("base.qcow2", |f| f.base_image))
    }

    pub(crate) fn control_fixture(&self) -> PathBuf {
        self.fixture_from("NESTLET_CONTROL_SMOKE_FIXTURE")
    }
    pub(crate) fn readiness_fixture(&self) -> PathBuf {
        self.fixture_from("NESTLET_QEMU_SMOKE_FIXTURE")
    }

    fn fixture_from(&self, var: &str) -> PathBuf {
        let fixture = PathBuf::from(
            env::var_os(var).unwrap_or_else(|| panic!("set {var} to the built fixture directory")),
        );
        let manifest = fixture.join("SHA256SUMS");
        for path in [
            self.kernel(&fixture),
            fixture.join("initramfs.cpio.gz"),
            self.base_image(&fixture),
            manifest.clone(),
        ] {
            assert!(
                path.is_file(),
                "required fixture input missing: {}",
                path.display()
            );
        }
        let output = Command::new(executable("sha256sum"))
            .args(["-c", "SHA256SUMS"])
            .current_dir(&fixture)
            .output()
            .expect("check guest fixture checksums");
        assert!(
            output.status.success(),
            "fixture checksum verification failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let digest = sha256(&manifest);
        let digest = digest
            .split(|byte| *byte == b' ')
            .next()
            .expect("manifest digest");
        println!(
            "fixture: {} | SHA256SUMS digest: {}",
            fixture.display(),
            String::from_utf8_lossy(digest)
        );
        fixture
    }

    pub(crate) fn resolver(&self) -> Ipv4Addr {
        self.backend
            .capabilities()
            .user_network
            .expect("requires user networking")
            .dns
    }

    pub(crate) fn host_backend(&self) -> BackendConfig {
        let fixture = self
            .fixture
            .as_ref()
            .expect("requires real guest fixture tools");
        fixture.host_backend.clone()
    }

    pub(crate) fn guest_ipv4(&self) -> Ipv4Addr {
        Ipv4Addr::new(10, 0, 2, 15)
    }

    pub(crate) fn host_ipv4(&self) -> Ipv4Addr {
        Ipv4Addr::new(10, 0, 2, 2)
    }

    pub(crate) fn assert_forward_collision_diagnostic(&self, cause: &str, collision: SocketAddrV4) {
        crate::qemu_specific::assert_forward_collision(cause, collision);
    }

    pub(crate) fn disk_from_raw(&self, raw: &Path, disk: &Path) {
        self.convert("raw", raw, "qcow2", disk);
    }
    pub(crate) fn disk_to_raw(&self, disk: &Path, raw: &Path) {
        self.convert("qcow2", disk, "raw", raw);
    }

    fn convert(&self, input_format: &str, input: &Path, output_format: &str, output: &Path) {
        let fixture = self
            .fixture
            .as_ref()
            .expect("requires real guest fixture tools");
        let Some(images) = &fixture.images else {
            // Raw disks are the backend's own format: nothing to convert.
            std::fs::copy(input, output).expect("copy guest fixture disk");
            return;
        };
        let result = Command::new(images)
            .args(["convert", "-f", input_format, "-O", output_format])
            .arg(input)
            .arg(output)
            .output()
            .expect("convert guest fixture disk");
        assert!(
            result.status.success(),
            "convert {} to {}: {}",
            input.display(),
            output.display(),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    /// File name of an instance's writable overlay, from the backend's disk format.
    pub(crate) fn overlay_file(&self) -> String {
        format!(
            "overlay.{}",
            self.backend.disks().overlay_format().extension()
        )
    }

    pub(crate) fn unavailable_backend(&self) -> Arc<dyn Backend> {
        Arc::new(Unavailable(self.backend()))
    }

    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::GuestControl => {
                self.macos_bundle.is_some()
                    || (self.fixture.is_some() && RealFixture::CAPABILITIES.contains(&capability))
            }
            Capability::WorkspaceDisk | Capability::LinuxOci => {
                self.fixture.is_some() && RealFixture::CAPABILITIES.contains(&capability)
            }
            Capability::LinuxGuest => self.fixture.is_some(),
            Capability::MacOsGuest => self.macos_bundle.is_some(),
            Capability::UserNetwork => self.backend.capabilities().user_network.is_some(),
            Capability::HostForwards => self
                .backend
                .capabilities()
                .user_network
                .is_some_and(|net| net.host_forwards),
            Capability::HostLoopback => env::var_os("NESTLET_TEST_NETWORK_HELPER").is_none(),
        }
    }
}

#[derive(Debug)]
struct Unavailable(Arc<dyn Backend>);

impl Backend for Unavailable {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn capabilities(&self) -> Capabilities<'_> {
        self.0.capabilities()
    }
    fn disks(&self) -> &dyn DiskStore {
        self.0.disks()
    }
    fn launch(
        &self,
        _: &MachineSpec<'_>,
        _: &Path,
        _: std::time::Duration,
    ) -> io::Result<Box<dyn Machine>> {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "VM executable is unavailable",
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Capability {
    GuestControl,
    WorkspaceDisk,
    UserNetwork,
    HostForwards,
    /// The guest reaches the host's 127.0.0.1 through its gateway: passt can, `nestlet-net` never.
    HostLoopback,
    LinuxOci,
    /// A Linux guest booted from the readiness and control fixtures.
    LinuxGuest,
    /// A macOS guest booted from a sealed bundle.
    MacOsGuest,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Tier {
    Lifecycle,
    Guest,
    Network,
    Images,
}

pub(crate) struct Case {
    pub(crate) name: &'static str,
    pub(crate) tier: Tier,
    pub(crate) requires: &'static [Capability],
    pub(crate) run: fn(&Harness),
}

#[derive(Debug)]
enum Outcome {
    Passed,
    Skipped(Capability),
    Failed,
}

fn execute(harness: &Harness, case: &Case) -> Outcome {
    if let Some(missing) = case
        .requires
        .iter()
        .copied()
        .find(|&cap| !harness.supports(cap))
    {
        Outcome::Skipped(missing)
    } else if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (case.run)(harness))).is_ok()
    {
        Outcome::Passed
    } else {
        Outcome::Failed
    }
}

fn evaluate(
    harness: &Harness,
    case: &Case,
    outcome: Option<Outcome>,
) -> Result<Outcome, &'static str> {
    match outcome {
        Some(outcome @ Outcome::Passed)
            if case.requires.iter().all(|cap| harness.supports(*cap)) =>
        {
            Ok(outcome)
        }
        Some(outcome @ Outcome::Skipped(cap))
            if case.requires.contains(&cap) && !harness.supports(cap) =>
        {
            Ok(outcome)
        }
        Some(Outcome::Passed) => Err("ran without a required capability"),
        Some(Outcome::Skipped(_)) => Err("skip does not name a missing required capability"),
        Some(Outcome::Failed) => Err("case failed"),
        None => Err("case did not run"),
    }
}

pub(crate) fn run_cases(harness: &Harness, cases: &[Case]) {
    assert!(!cases.is_empty(), "no conformance cases selected");
    let results: Vec<_> = cases.iter().map(|case| execute(harness, case)).collect();
    let mut results = results.into_iter();
    let mut failures = Vec::new();
    println!("case | tier | backend | result");
    for case in cases {
        print!(
            "{} | {:?} | {} | ",
            case.name,
            case.tier,
            harness.backend.name()
        );
        match evaluate(harness, case, results.next()) {
            Ok(Outcome::Passed) => println!("passed"),
            Ok(Outcome::Skipped(cap)) => println!("skipped: missing {cap:?}"),
            Ok(Outcome::Failed) => unreachable!("failed outcomes cannot pass evaluation"),
            Err(error) => {
                println!("failed: {error}");
                failures.push(case.name);
            }
        }
    }
    assert!(
        failures.is_empty(),
        "conformance failed: {}",
        failures.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_backend_is_not_qemu() {
        let Err(error) = crate::registry::lookup("no-such-backend") else {
            panic!("unregistered backend selected");
        };
        assert!(error.contains("no-such-backend"));
    }

    #[test]
    fn reports_only_missing_requirements_as_skips_and_preserves_failures() {
        let backend = Arc::new(crate::scripted::ScriptedBackend::ready());
        let harness = Harness::scripted(backend, Platform::LINUX_AARCH64);
        let mut case = Case {
            name: "check",
            tier: Tier::Guest,
            requires: &[Capability::GuestControl],
            run: |_| panic!("example failure"),
        };
        assert!(matches!(
            evaluate(&harness, &case, Some(execute(&harness, &case))),
            Ok(Outcome::Skipped(Capability::GuestControl))
        ));
        assert_eq!(
            evaluate(&harness, &case, Some(Outcome::Passed)).unwrap_err(),
            "ran without a required capability"
        );
        case.requires = &[Capability::UserNetwork];
        assert_eq!(
            evaluate(
                &harness,
                &case,
                Some(Outcome::Skipped(Capability::UserNetwork))
            )
            .unwrap_err(),
            "skip does not name a missing required capability"
        );
        assert_eq!(
            evaluate(&harness, &case, None).unwrap_err(),
            "case did not run"
        );
        assert_eq!(
            evaluate(&harness, &case, Some(execute(&harness, &case))).unwrap_err(),
            "case failed"
        );
    }
}
