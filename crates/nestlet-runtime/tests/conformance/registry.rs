use nestlet_runtime::{BackendConfig, VzGuest};
use std::env;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

pub(crate) fn executable(name: &str) -> PathBuf {
    env::split_paths(&env::var_os("PATH").expect("PATH is required for conformance"))
        .map(|dir| dir.join(name))
        .find(|path| {
            fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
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
        helper.is_absolute()
            && fs::metadata(&helper)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0),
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
    BackendConfig::Vz {
        helper,
        guest: VzGuest::Linux,
    }
}

fn qemu() -> BackendConfig {
    OpenOptions::new()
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
        "backend: QEMU/KVM | host: {} {} {} | {}",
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
