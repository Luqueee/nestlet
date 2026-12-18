#[cfg(not(feature = "fault-injection"))]
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[path = "host_grpc/real_qemu.rs"]
mod real_qemu;
#[path = "conformance/registry.rs"]
mod registry;

/// The artifact check: a host built without `fault-injection` refuses a configuration holding
/// `system.faults` and exits before it binds its socket.
#[cfg(not(feature = "fault-injection"))]
#[test]
fn a_default_host_refuses_faults_without_serving() {
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let socket = dir.path().join("host.sock");
    let config = dir.path().join("host.json");
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "socket": socket,
            "images": { "fixture": dir.path() },
            "backend": { "kind": "qemu" },
            "assets": {
                "kernel": "/kernel", "initramfs": "/initramfs", "boot_image": "/boot",
                "blank_disk": "/blank", "cache_dir": "/cache"
            },
            "system": {
                "store": "/store",
                "firmware": { "code": "/code", "vars_template": "/vars" },
                "faults": { "qemu_terminate": { "mode": "ignore" } }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nestlet-host"))
        .arg(&config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fault injection is not compiled into this host"),
        "{stderr}"
    );
    assert!(!socket.exists());
}
