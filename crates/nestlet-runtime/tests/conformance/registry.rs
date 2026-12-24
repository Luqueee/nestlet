use nestlet_runtime::{BackendConfig, VzGuest};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn is_program(path: &Path) -> bool {
    path.is_file() && (cfg!(windows) || crate::test_support::mode(path) & 0o111 != 0)
}

pub(crate) fn executable(name: &str) -> PathBuf {
    env::split_paths(&env::var_os("PATH").expect("PATH is required for conformance"))
        .map(|dir| dir.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
        .find(|path| is_program(path))
        .map(|path| std::path::absolute(path).expect("resolve executable path"))
        .unwrap_or_else(|| panic!("required executable {name} not found on PATH"))
}

type OpenBackend = fn() -> BackendConfig;
const BACKENDS: &[(&str, OpenBackend)] = &[("qemu", qemu), ("vz", vz)];

pub(crate) fn lookup(name: &str) -> Result<OpenBackend, String> {
    BACKENDS
        .iter()
        .find_map(|&(id, open)| (id == name).then_some(open))
        .ok_or_else(|| format!("unknown NESTLET_TEST_BACKEND {name:?}"))
}

pub(crate) fn selected_backend() -> BackendConfig {
    let name = match env::var("NESTLET_TEST_BACKEND") {
        Ok(name) => name,
        Err(env::VarError::NotPresent) => "qemu".into(),
        Err(error) => panic!("invalid NESTLET_TEST_BACKEND: {error}"),
    };
    lookup(&name).unwrap_or_else(|error| panic!("{error}"))()
}

/// The bundle digest (SHA-256 of its manifest) and what the manifest records, for the
/// evidence printed with the results. The runtime verifies every file before each start.
fn bundle_evidence(bundle: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    let manifest = fs::read(bundle.join("manifest.json")).expect("read the bundle manifest");
    let digest: String = Sha256::digest(&manifest)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let value: serde_json::Value = serde_json::from_slice(&manifest).expect("parse the manifest");
    format!(
        "bundle: {} | bundle digest: {digest} | guest build: {} | agent: {}",
        bundle.display(),
        value["guest_build"].as_str().unwrap_or("not recorded"),
        value["agent_sha256"].as_str().unwrap_or("not recorded"),
    )
}

/// Virtualization.framework through the signed helper. It needs a Mac: anywhere else this
/// fails at selection, naming what is missing, before any case can pass by not running.
fn vz() -> BackendConfig {
    assert!(
        env::consts::OS == "macos" && env::consts::ARCH == "aarch64",
        "VZ conformance requires a macOS aarch64 host, not {} {}",
        env::consts::OS,
        env::consts::ARCH
    );
    let helper = PathBuf::from(env::var_os("NESTLET_VZ_HELPER").expect(
        "set NESTLET_VZ_HELPER to the absolute path of the signed nestlet-vz-helper executable",
    ));
    assert!(
        helper.is_absolute() && is_program(&helper),
        "NESTLET_VZ_HELPER must be an absolute path to an executable file: {}",
        helper.display()
    );
    let version = Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .expect("query macOS version");
    assert!(version.status.success(), "cannot identify conformance host");
    println!(
        "backend: vz | host: {} {} macOS {} | helper: {}",
        env::consts::OS,
        env::consts::ARCH,
        String::from_utf8_lossy(&version.stdout).trim(),
        helper.display()
    );
    let Some(bundle) = env::var_os("NESTLET_VZ_MACOS_BUNDLE").map(PathBuf::from) else {
        return BackendConfig::Vz {
            helper: Some(helper),
            guest: VzGuest::Linux,
        };
    };
    assert!(
        bundle.is_absolute() && bundle.is_dir(),
        "NESTLET_VZ_MACOS_BUNDLE must be an absolute path to a bundle directory: {}",
        bundle.display()
    );
    println!("guest: macos | {}", bundle_evidence(&bundle));
    BackendConfig::Vz {
        helper: Some(helper),
        guest: VzGuest::MacOs { bundle },
    }
}

fn qemu() -> BackendConfig {
    #[cfg(not(windows))]
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .expect("QEMU conformance requires accessible /dev/kvm");
    let system = executable("qemu-system-x86_64");
    let images = executable("qemu-img");
    let kernel = Command::new("uname")
        .arg("-r")
        .output()
        .expect("query host kernel");
    let version = Command::new(&system)
        .arg("--version")
        .output()
        .expect("query QEMU version");
    assert!(
        kernel.status.success() && version.status.success(),
        "cannot identify conformance host"
    );
    println!(
        "backend: QEMU/{} | host: {} {} {} | {}",
        if cfg!(windows) { "WHPX" } else { "KVM" },
        env::consts::OS,
        env::consts::ARCH,
        String::from_utf8_lossy(&kernel.stdout).trim(),
        String::from_utf8_lossy(&version.stdout)
            .lines()
            .next()
            .unwrap_or("unknown QEMU version")
    );
    BackendConfig::Qemu {
        qemu: Some(system),
        qemu_img: Some(images),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_backends_are_registered_and_unknown_names_are_rejected() {
        assert!(lookup("qemu").is_ok() && lookup("vz").is_ok());
        assert!(lookup("hyperv").unwrap_err().contains("hyperv"));
    }

    /// Without a Mac, selecting VZ must stop at once and say why, not run nothing.
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    #[test]
    #[should_panic(expected = "VZ conformance requires a macOS aarch64 host")]
    fn vz_is_refused_off_apple_silicon() {
        vz();
    }
}
