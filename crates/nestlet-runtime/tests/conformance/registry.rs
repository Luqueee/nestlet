use nestlet_runtime::BackendConfig;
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
const BACKENDS: &[(&str, OpenBackend)] = &[("qemu", qemu)];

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
