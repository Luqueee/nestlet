use std::path::Path;

/// Give `path` the permissions `mode`, of which Windows only takes whether a file can be written.
pub(crate) fn set_mode(path: impl AsRef<Path>, mode: u32) {
    let path = path.as_ref();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    #[cfg(unix)]
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, mode);
    #[cfg(windows)]
    permissions.set_readonly(path.is_file() && mode & 0o200 == 0);
    std::fs::set_permissions(path, permissions).unwrap();
}

/// The permissions of `path`. Windows has none: a file that cannot be written is `0444`, and
/// what is private to its owner elsewhere takes the access of its directory.
pub(crate) fn mode(path: impl AsRef<Path>) -> u32 {
    let metadata = std::fs::metadata(path).unwrap();
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o7777;
    #[cfg(windows)]
    match (metadata.is_dir(), metadata.permissions().readonly()) {
        (true, _) => 0o700,
        (false, true) => 0o444,
        (false, false) => 0o600,
    }
}

#[cfg(unix)]
pub(crate) use std::os::unix::fs::symlink;

#[cfg(windows)]
pub(crate) fn symlink(target: impl AsRef<Path>, link: impl AsRef<Path>) -> std::io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let link = link.as_ref();
    let named = link.parent().unwrap().join(&target);
    if named.is_dir() {
        symlink_dir(target, link)
    } else {
        symlink_file(target, link)
    }
}

/// A connected pair of the streams this host talks to guests over.
pub(crate) fn stream_pair() -> (nestlet_vmm::sys::LocalStream, nestlet_vmm::sys::LocalStream) {
    use nestlet_vmm::sys::LocalStream;
    #[cfg(unix)]
    return LocalStream::pair().unwrap();
    #[cfg(windows)]
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pair");
        let listener = nestlet_vmm::sys::LocalListener::bind(&path).unwrap();
        let ours = LocalStream::connect(&path).unwrap();
        (ours, listener.accept().unwrap().0)
    }
}

#[cfg(unix)]
pub(crate) fn write_executable(path: &Path, contents: &str) {
    // A separate writer prevents concurrent forked test children inheriting a writable executable FD.
    let status = std::process::Command::new("/bin/sh")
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
    set_mode(path, 0o700);
}
