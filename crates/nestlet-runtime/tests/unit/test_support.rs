use std::path::Path;
use std::process::Command;

pub(crate) fn write_executable(path: &Path, contents: &str) {
    // A separate writer prevents concurrent forked test children inheriting a writable executable FD.
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            "printf '%s' \"$1\" > \"$2\"",
            "fixture-writer",
            contents,
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}
