use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("nestlet-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("root/d")).unwrap();
        std::fs::create_dir_all(path.join("outside")).unwrap();
        Self(path)
    }
    fn root(&self) -> OwnedFd {
        let fd = unsafe {
            libc::open(
                CString::new(self.0.join("root").to_str().unwrap())
                    .unwrap()
                    .as_ptr(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        assert!(fd >= 0);
        unsafe { OwnedFd::from_raw_fd(fd) }
    }
    fn at(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(root: &OwnedFd, path: &str, data: &[u8]) -> io::Result<u64> {
    let mut writer = Writer::create_in(root, path, 0, 1 << 20)?;
    writer.write(data)?;
    writer.commit()
}

fn read_all(root: &OwnedFd, path: &str, max: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    read_in(root, path, max, |chunk| {
        out.extend(chunk);
        true
    })?;
    Ok(out)
}

fn kind<T: std::fmt::Debug>(result: io::Result<T>) -> io::ErrorKind {
    result.unwrap_err().kind()
}

#[test]
fn binary_contents_round_trip_across_chunks() {
    let scratch = Scratch::new("binary");
    let root = scratch.root();
    let data: Vec<u8> = (0..CHUNK * 3 + 17).map(|n| (n % 256) as u8).collect();
    assert_eq!(write(&root, "/d/blob", &data).unwrap(), data.len() as u64);
    assert_eq!(read_all(&root, "/d/blob", 1 << 20).unwrap(), data);
    assert_eq!(std::fs::read(scratch.at("root/d/blob")).unwrap(), data);
    assert_eq!(
        std::fs::metadata(scratch.at("root/d/blob"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o644
    );
}

#[test]
fn a_write_replaces_atomically_and_applies_the_mode() {
    let scratch = Scratch::new("replace");
    let root = scratch.root();
    write(&root, "/f", b"old").unwrap();
    let mut writer = Writer::create_in(&root, "/f", 0o600, 10).unwrap();
    writer.write(b"new").unwrap();
    assert_eq!(std::fs::read(scratch.at("root/f")).unwrap(), b"old");
    writer.commit().unwrap();
    assert_eq!(std::fs::read(scratch.at("root/f")).unwrap(), b"new");
    assert_eq!(
        std::fs::metadata(scratch.at("root/f"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o600
    );
}

#[test]
fn a_dropped_or_oversized_write_leaves_nothing() {
    let scratch = Scratch::new("abandon");
    let root = scratch.root();
    let mut writer = Writer::create_in(&root, "/d/f", 0, 4).unwrap();
    writer.write(b"1234").unwrap();
    assert_eq!(kind(writer.write(b"5")), io::ErrorKind::FileTooLarge);
    drop(writer);
    assert_eq!(std::fs::read_dir(scratch.at("root/d")).unwrap().count(), 0);
}

#[test]
fn links_that_leave_the_root_are_refused_without_touching_their_target() {
    let scratch = Scratch::new("escape");
    let root = scratch.root();
    let target = scratch.at("outside/secret");
    std::fs::write(&target, b"secret").unwrap();
    symlink(&target, scratch.at("root/abs")).unwrap();
    symlink(scratch.at("outside"), scratch.at("root/dir")).unwrap();
    symlink("../outside", scratch.at("root/up")).unwrap();
    symlink("../../outside/secret", scratch.at("root/d/rel")).unwrap();
    for path in [
        "/abs",
        "/dir/secret",
        "/up/secret",
        "/d/rel",
        "/d/../../outside/secret",
    ] {
        assert_eq!(
            kind(read_all(&root, path, 100)),
            io::ErrorKind::PermissionDenied,
            "{path}"
        );
        assert_eq!(
            kind(write(&root, path, b"overwritten")),
            io::ErrorKind::PermissionDenied,
            "{path}"
        );
    }
    assert_eq!(
        kind(write(&root, "/up/new", b"x")),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"secret");
    assert!(!scratch.at("outside/new").exists());
    assert_eq!(std::fs::read_dir(scratch.at("outside")).unwrap().count(), 1);
}

#[test]
fn a_link_that_stays_inside_reads_but_is_never_written_through() {
    let scratch = Scratch::new("inside");
    let root = scratch.root();
    write(&root, "/d/real", b"inside").unwrap();
    symlink("d/real", scratch.at("root/link")).unwrap();
    symlink("d", scratch.at("root/dirlink")).unwrap();
    assert_eq!(read_all(&root, "/link", 100).unwrap(), b"inside");
    write(&root, "/dirlink/other", b"via dir").unwrap();
    assert_eq!(
        std::fs::read(scratch.at("root/d/other")).unwrap(),
        b"via dir"
    );
    assert_eq!(
        kind(write(&root, "/link", b"x")),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(std::fs::read(scratch.at("root/d/real")).unwrap(), b"inside");
}

#[test]
fn reads_are_bounded_and_regular_only() {
    let scratch = Scratch::new("bounds");
    let root = scratch.root();
    write(&root, "/f", b"12345").unwrap();
    assert_eq!(read_all(&root, "/f", 5).unwrap(), b"12345");
    assert_eq!(kind(read_all(&root, "/f", 4)), io::ErrorKind::FileTooLarge);
    assert_eq!(kind(read_all(&root, "/d", 4)), io::ErrorKind::InvalidInput);
    assert_eq!(
        kind(read_all(&root, "/missing", 4)),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        kind(write(&root, "/missing/f", b"x")),
        io::ErrorKind::NotFound
    );
    let mut received = Vec::new();
    read_in(&root, "/f", 5, |chunk| {
        received.push(chunk);
        false
    })
    .unwrap();
    assert_eq!(received.len(), 1);
}

#[test]
fn malformed_paths_are_rejected() {
    let scratch = Scratch::new("paths");
    let root = scratch.root();
    for path in ["", "f", "d/f", "/", "/d/", "/d/.", "/d/..", "/a\0b"] {
        assert_eq!(
            kind(read_all(&root, path, 4)),
            io::ErrorKind::InvalidInput,
            "{path:?}"
        );
        assert_eq!(
            kind(write(&root, path, b"x")),
            io::ErrorKind::InvalidInput,
            "{path:?}"
        );
    }
    assert!(Writer::create_in(&root, "/f", 0o17777, 4).is_err());
    assert!(Writer::create_in(&root, "/f", 0, 0).is_err());
}
