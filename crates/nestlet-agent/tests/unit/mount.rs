use super::*;
use std::ffi::CString;
use std::os::fd::FromRawFd;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("nestlet-mount-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("root/real")).unwrap();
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

fn inode(fd: &OwnedFd) -> u64 {
    std::fs::metadata(format!("/proc/self/fd/{}", fd.as_raw_fd()))
        .unwrap()
        .ino()
}

#[test]
fn missing_directories_are_created_beneath_the_root_and_the_last_is_returned() {
    let scratch = Scratch::new("create");
    let fd = directory_in(&scratch.root(), "/a/b/c").unwrap();
    assert!(scratch.at("root/a/b/c").is_dir());
    assert_eq!(
        inode(&fd),
        std::fs::metadata(scratch.at("root/a/b/c")).unwrap().ino()
    );
    // An existing directory is reused and keeps its contents.
    std::fs::write(scratch.at("root/real/keep"), b"x").unwrap();
    let again = directory_in(&scratch.root(), "/real").unwrap();
    assert_eq!(
        inode(&again),
        std::fs::metadata(scratch.at("root/real")).unwrap().ino()
    );
    assert!(scratch.at("root/real/keep").is_file());
}

#[test]
fn a_link_that_stays_beneath_the_root_is_followed() {
    let scratch = Scratch::new("inside");
    symlink("real", scratch.at("root/alias")).unwrap();
    let fd = directory_in(&scratch.root(), "/alias/sub").unwrap();
    assert!(scratch.at("root/real/sub").is_dir());
    assert_eq!(
        inode(&fd),
        std::fs::metadata(scratch.at("root/real/sub"))
            .unwrap()
            .ino()
    );
}

#[test]
fn links_and_paths_that_leave_the_root_create_and_reach_nothing() {
    let scratch = Scratch::new("escape");
    let outside = scratch.at("outside");
    symlink(&outside, scratch.at("root/absolute")).unwrap();
    symlink("../outside", scratch.at("root/relative")).unwrap();
    for path in [
        "/absolute",
        "/absolute/sub",
        "/relative",
        "/relative/sub",
        "/real/../../outside",
    ] {
        let error = directory_in(&scratch.root(), path).unwrap_err();
        assert_eq!(
            error.kind(),
            if path.contains("..") {
                io::ErrorKind::InvalidInput
            } else {
                io::ErrorKind::PermissionDenied
            },
            "{path}: {error}"
        );
    }
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn a_file_in_the_way_is_not_replaced() {
    let scratch = Scratch::new("file");
    std::fs::write(scratch.at("root/file"), b"x").unwrap();
    let error = directory_in(&scratch.root(), "/file/sub").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    assert_eq!(std::fs::read(scratch.at("root/file")).unwrap(), b"x");
}

#[test]
fn only_absolute_normalized_paths_are_accepted() {
    for path in [
        "", "/", "data", "/data/", "/a//b", "/a/./b", "/a/..", "/a\0b",
    ] {
        assert_eq!(
            components(path).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "{path:?}"
        );
    }
    assert_eq!(components("/a/b").unwrap(), ["a", "b"]);
    assert_eq!(
        components(&format!("/{}", "a".repeat(MAX_PATH)))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn a_tag_is_one_to_thirty_six_graphic_bytes_without_a_comma() {
    for tag in ["", &"t".repeat(37), "a,b", "a b", "tä"] {
        assert!(check_tag(tag).is_err(), "{tag:?}");
    }
    check_tag("nstdir0").unwrap();
    check_tag(&"t".repeat(36)).unwrap();
}
