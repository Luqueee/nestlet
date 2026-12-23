use super::*;
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "nestlet-confined-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn resolves_internal_links_and_confines_parents_and_external_links() {
    let f = Fixture::new();
    let root = f.0.join("root");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("target"), b"ok").unwrap();
    symlink("../target", root.join("sub/relative")).unwrap();
    symlink(root.join("target"), root.join("absolute")).unwrap();
    for link in [root.join("sub/relative"), root.join("absolute")] {
        let (resolved, _) = open_beneath(&root, &link, false, false).unwrap();
        assert!(open_beneath(&root, &link, true, false).is_err());
        assert_eq!(resolved, root.join("target"));
    }
    let outside = f.0.join("outside");
    std::fs::write(&outside, b"secret").unwrap();
    symlink(&outside, root.join("escape")).unwrap();
    assert!(open_beneath(&root, &root.join("escape"), false, false).is_err());
    assert!(open_beneath(&root, &root.join("sub/../../outside"), false, false).is_err());
    symlink("loop-b", root.join("loop-a")).unwrap();
    symlink("loop-a", root.join("loop-b")).unwrap();
    assert!(open_beneath(&root, &root.join("loop-a"), false, false).is_err());
    symlink(root.join("target"), f.0.join("external-alias")).unwrap();
    assert!(open_beneath(&root, &f.0.join("external-alias"), false, false).is_err());
}

#[test]
fn child_backing_alias_is_bound_to_the_owners_root_descriptor() {
    let f = Fixture::new();
    let first = f.0.join("first");
    let second = f.0.join("second");
    std::fs::create_dir_all(first.join("disks")).unwrap();
    std::fs::create_dir_all(second.join("disks")).unwrap();
    let first_fd = File::open(&first).unwrap();
    let second_fd = File::open(&second).unwrap();
    let owner = std::sync::Arc::new(
        crate::ProcessOwner::with_descriptor(std::sync::Arc::new(()), first_fd.as_raw_fd(), 253)
            .unwrap(),
    );
    let parent = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        first_fd.as_raw_fd()
    ));
    let other = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        second_fd.as_raw_fd()
    ));
    let child_path = Path::new("/proc/self/fd/253/disks/base");
    let owned_root = resolve_owned_root(&parent.join("disks"), Some(&owner)).unwrap();
    let source = owner.mapped_descriptor().unwrap().0;
    assert_eq!(
        owned_root,
        PathBuf::from(format!("/proc/{}/fd/{source}/disks", std::process::id()))
    );
    assert!(resolve_owned_root(&other.join("disks"), Some(&owner)).is_err());
    assert_eq!(
        resolve_child_alias(&parent.join("disks"), child_path, Some(&owner)).unwrap(),
        parent.join("disks/base")
    );
    assert_eq!(
        resolve_child_alias(&owned_root, child_path, Some(&owner)).unwrap(),
        owned_root.join("base")
    );
    assert!(resolve_child_alias(&other.join("disks"), child_path, Some(&owner)).is_err());
    assert!(resolve_child_alias(Path::new("/tmp"), child_path, Some(&owner)).is_err());
}

#[test]
fn owned_file_open_pins_inode_and_rejects_symlink_and_other_storage() {
    use std::io::Read;

    let f = Fixture::new();
    let root = f.0.join("root");
    let other = f.0.join("other");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::write(root.join("disk"), b"original").unwrap();
    std::fs::write(other.join("disk"), b"outside").unwrap();
    let root_fd = File::open(&root).unwrap();
    let other_fd = File::open(&other).unwrap();
    let owner =
        crate::ProcessOwner::with_descriptor(std::sync::Arc::new(()), root_fd.as_raw_fd(), 253)
            .unwrap();
    let alias = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        root_fd.as_raw_fd()
    ));
    let other_alias = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        other_fd.as_raw_fd()
    ));

    let mut pinned = owner.open_storage_file(&alias.join("disk")).unwrap();
    std::fs::rename(root.join("disk"), root.join("held")).unwrap();
    symlink(other.join("disk"), root.join("disk")).unwrap();
    assert!(owner.open_storage_file(&alias.join("disk")).is_err());
    assert!(
        owner
            .open_storage_file(&alias.join("../other/disk"))
            .is_err()
    );
    assert!(owner.open_storage_file(&other_alias.join("disk")).is_err());
    assert!(
        owner
            .open_storage_file(Path::new("/proc/self/fd/253/disk"))
            .is_err()
    );
    let mut text = String::new();
    pinned.read_to_string(&mut text).unwrap();
    assert_eq!(text, "original");
}

#[test]
fn created_file_cleanup_stays_in_the_pinned_parent_after_replacement() {
    let f = Fixture::new();
    let root = f.0.join("root");
    let outside = f.0.join("outside");
    std::fs::create_dir_all(root.join("staging")).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("disk"), b"keep").unwrap();
    let root_fd = File::open(&root).unwrap();
    let owner =
        crate::ProcessOwner::with_descriptor(std::sync::Arc::new(()), root_fd.as_raw_fd(), 253)
            .unwrap();
    let alias = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        root_fd.as_raw_fd()
    ));
    let created = owner
        .create_storage_file(&alias.join("staging/disk"))
        .unwrap();
    std::fs::rename(root.join("staging"), root.join("held")).unwrap();
    symlink(&outside, root.join("staging")).unwrap();
    assert!(
        owner
            .create_storage_file(&alias.join("staging/new"))
            .is_err()
    );
    drop(created);
    assert!(!root.join("held/disk").exists());
    assert_eq!(std::fs::read(outside.join("disk")).unwrap(), b"keep");
}

#[test]
fn rejects_truncated_unknown_and_external_data_headers() {
    let f = Fixture::new();
    let path = f.0.join("disk");
    std::fs::write(&path, b"QFI\xfb").unwrap();
    assert!(check_header(&File::open(&path).unwrap()).is_err());
    let mut header = [0u8; 104];
    header[..4].copy_from_slice(b"QFI\xfb");
    header[4..8].copy_from_slice(&4u32.to_be_bytes());
    std::fs::write(&path, header).unwrap();
    assert!(check_header(&File::open(&path).unwrap()).is_err());
    header[4..8].copy_from_slice(&3u32.to_be_bytes());
    header[72..80].copy_from_slice(&(1u64 << 2).to_be_bytes());
    std::fs::write(&path, header).unwrap();
    assert!(
        check_header(&File::open(&path).unwrap())
            .unwrap_err()
            .to_string()
            .contains("external data")
    );
}

#[test]
#[ignore = "requires qemu-img and Linux user namespaces"]
fn real_owned_qemu_img_creates_and_converts_a_pinned_chain() {
    let f = Fixture::new();
    let root = f.0.join("root");
    std::fs::create_dir(&root).unwrap();
    let base = root.join("base");
    let tool_path = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("qemu-img"))
        .find(|path| path.is_file())
        .expect("qemu-img is required");
    let tool = tool_path.as_path();
    let timeout = Duration::from_secs(10);
    assert!(
        Command::new(tool)
            .args(["create", "-f", "qcow2"])
            .arg(&base)
            .arg("1M")
            .status()
            .unwrap()
            .success()
    );
    let root_fd = File::open(&root).unwrap();
    let owner = std::sync::Arc::new(
        crate::ProcessOwner::with_descriptor(std::sync::Arc::new(()), root_fd.as_raw_fd(), 253)
            .unwrap(),
    );
    let alias = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        root_fd.as_raw_fd()
    ));
    let overlay = alias.join("overlay");
    super::super::create_overlay(
        tool,
        &alias.join("base"),
        overlay.clone(),
        timeout,
        Some(&owner),
    )
    .unwrap();
    let chain = pin_chain(tool, &overlay, &alias, timeout, Some(&owner), false, true).unwrap();
    assert_eq!(chain.nodes.len(), 2);
    let output = alias.join("converted");
    super::super::convert_overlay(tool, &overlay, output.clone(), timeout, Some(&owner)).unwrap();
    assert_eq!(
        pin_chain(tool, &output, &alias, timeout, Some(&owner), false, true)
            .unwrap()
            .nodes
            .len(),
        1
    );
    // A machine starts with at most this many layers, so none can be created beyond them.
    let mut top = overlay;
    for layer in 3..=MAX_CHAIN_DEPTH {
        let next = alias.join(format!("layer{layer}"));
        super::super::create_overlay(tool, &top, next.clone(), timeout, Some(&owner)).unwrap();
        top = next;
    }
    assert_eq!(
        pin_chain(tool, &top, &alias, timeout, Some(&owner), false, true)
            .unwrap()
            .nodes
            .len(),
        MAX_CHAIN_DEPTH
    );
    let error = super::super::create_overlay(tool, &top, alias.join("over"), timeout, Some(&owner))
        .unwrap_err();
    assert_eq!(error.source.kind(), std::io::ErrorKind::Unsupported);
}

#[test]
#[ignore = "requires qemu-img"]
fn real_qemu_img_rejects_external_backing_and_data_before_opening_them() {
    use std::process::Command;
    let f = Fixture::new();
    let root = f.0.join("root");
    std::fs::create_dir(&root).unwrap();
    let tool = Path::new("qemu-img");
    let timeout = Duration::from_secs(3);
    let foreign = f.0.join("missing");
    let overlay = root.join("overlay");
    assert!(
        Command::new(tool)
            .args(["create", "-u", "-f", "qcow2", "-F", "qcow2", "-b"])
            .arg(&foreign)
            .arg(&overlay)
            .arg("1M")
            .status()
            .unwrap()
            .success()
    );
    let failure = verify_chain(tool, &overlay, &root, timeout, None).unwrap_err();
    assert!(
        failure.source.to_string().contains("outside"),
        "{failure:?}"
    );
    let remote = root.join("remote");
    assert!(
        Command::new(tool)
            .args([
                "create",
                "-u",
                "-f",
                "qcow2",
                "-F",
                "qcow2",
                "-b",
                "nbd://127.0.0.1:1/secret",
            ])
            .arg(&remote)
            .arg("1M")
            .status()
            .unwrap()
            .success()
    );
    let failure = verify_chain(tool, &remote, &root, timeout, None).unwrap_err();
    assert!(
        failure.source.to_string().contains("non-local"),
        "{failure:?}"
    );
    let data = f.0.join("data");
    let image = root.join("data-image");
    assert!(
        Command::new(tool)
            .args(["create", "-f", "qcow2", "-o"])
            .arg(format!("data_file={}", data.display()))
            .arg(&image)
            .arg("1M")
            .status()
            .unwrap()
            .success()
    );
    let _ = std::fs::remove_file(&data);
    let data_c = CString::new(data.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(data_c.as_ptr(), 0o600) }, 0);
    let failure = verify_chain(tool, &image, &root, timeout, None).unwrap_err();
    assert!(
        failure.source.to_string().contains("external data"),
        "{failure:?}"
    );
}

#[test]
#[ignore = "requires qemu-img"]
fn real_qemu_img_enforces_backing_format_and_accepts_explicit_root_aliases() {
    let f = Fixture::new();
    let root = f.0.join("root");
    std::fs::create_dir(&root).unwrap();
    let base = root.join("base");
    let child = root.join("child");
    let raw_child = root.join("raw-child");
    let tool = Path::new("qemu-img");
    let timeout = Duration::from_secs(10);
    assert!(
        Command::new(tool)
            .args(["create", "-f", "qcow2"])
            .arg(&base)
            .arg("1M")
            .status()
            .unwrap()
            .success()
    );
    for (format, image) in [("qcow2", &child), ("raw", &raw_child)] {
        assert!(
            Command::new(tool)
                .args(["create", "-f", "qcow2", "-F", format, "-b"])
                .arg(&base)
                .arg(image)
                .status()
                .unwrap()
                .success()
        );
    }
    let failure = verify_chain(tool, &raw_child, &root, timeout, None).unwrap_err();
    assert!(
        failure.source.to_string().contains("not qcow2"),
        "{failure:?}"
    );

    let chain = pin_chain(tool, &child, &root, timeout, None, false, true).unwrap();
    assert_eq!(chain.nodes.len(), 2);
    let held = root.join("held-base");
    std::fs::rename(&base, &held).unwrap();
    symlink("/etc/passwd", &base).unwrap();
    assert!(check_header(&chain.nodes[1].1).is_ok());
    std::fs::remove_file(&base).unwrap();
    std::fs::rename(&held, &base).unwrap();

    let alias = f.0.join("root-alias");
    symlink(&root, &alias).unwrap();
    let expected = child.canonicalize().unwrap();
    assert_eq!(
        verify_chain(tool, &alias.join("child"), &alias, timeout, None).unwrap(),
        expected
    );

    let cwd = std::env::current_dir().unwrap();
    let mut relative = PathBuf::new();
    for component in cwd.components() {
        if matches!(component, Component::Normal(_)) {
            relative.push("..");
        }
    }
    relative.push(alias.strip_prefix("/").unwrap());
    assert_eq!(
        verify_chain(tool, &relative.join("child"), &relative, timeout, None).unwrap(),
        expected
    );
}
