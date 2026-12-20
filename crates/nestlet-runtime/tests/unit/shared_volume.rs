use std::{
    ffi::OsString,
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink},
    path::Path,
};

use super::*;

fn copy(source: &Path, destination: &Path) -> i32 {
    let uid = rustix::process::geteuid().as_raw().to_string();
    let args: Vec<OsString> = vec![
        "--copy-worker".into(),
        uid.into(),
        source.into(),
        destination.into(),
    ];
    worker(&args)
}

fn xattr(path: &Path, name: &str) -> Option<Vec<u8>> {
    let mut buf = [0u8; 64];
    let n = rustix::fs::lgetxattr(path, name, &mut buf).ok()?;
    Some(buf[..n].to_vec())
}

fn mkfifo(path: &Path) {
    rustix::fs::mknodat(
        rustix::fs::CWD,
        path,
        FileType::Fifo,
        Mode::from_raw_mode(0o640),
        0,
    )
    .unwrap();
}

type EntrySnapshot = (String, u32, u64, i64, i64, u64, Option<Vec<u8>>);

/// What the original must keep: kind, content, ids, mode, mtime and xattr of every entry.
fn snapshot(root: &Path) -> Vec<EntrySnapshot> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let m = fs::symlink_metadata(&path).unwrap();
            if m.is_dir() {
                stack.push(path.clone());
            }
            out.push((
                path.strip_prefix(root).unwrap().display().to_string(),
                m.mode(),
                m.ino(),
                m.mtime(),
                m.mtime_nsec(),
                m.len(),
                xattr(&path, "user.k"),
            ));
        }
    }
    out.sort();
    out
}

#[test]
fn copy_is_faithful_and_leaves_the_source_untouched() {
    let d = tempfile::tempdir().unwrap();
    let (s, t) = (d.path().join("s"), d.path().join("t"));
    fs::create_dir_all(s.join("a/b")).unwrap();
    fs::create_dir(&t).unwrap();
    fs::set_permissions(&t, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&s, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(s.join("narrow")).unwrap();
    fs::create_dir(s.join("ro")).unwrap();
    fs::write(s.join("ro/file"), "r").unwrap();
    fs::set_permissions(s.join("narrow"), fs::Permissions::from_mode(0o711)).unwrap();
    fs::set_permissions(s.join("ro"), fs::Permissions::from_mode(0o500)).unwrap();
    fs::write(s.join("a/b/f"), "hi").unwrap();
    fs::set_permissions(s.join("a/b/f"), fs::Permissions::from_mode(0o4755)).unwrap();
    rustix::fs::lsetxattr(
        s.join("a/b/f"),
        "user.k",
        b"v",
        rustix::fs::XattrFlags::empty(),
    )
    .expect("the temp directory must support user xattrs");
    fs::hard_link(s.join("a/b/f"), s.join("a/h")).unwrap();
    symlink("/etc/passwd", s.join("l")).unwrap();
    symlink("a", s.join("ld")).unwrap();
    mkfifo(&s.join("p"));
    fs::set_permissions(s.join("a"), fs::Permissions::from_mode(0o555)).unwrap();
    let before = snapshot(&s);

    assert_eq!(copy(&s, &t), 0);

    assert_eq!(snapshot(&s), before);
    let (sm, tm) = (fs::metadata(&s).unwrap(), fs::metadata(&t).unwrap());
    assert_eq!(
        (tm.mtime(), tm.mtime_nsec()),
        (sm.mtime(), sm.mtime_nsec()),
        "root times follow the source"
    );
    assert_eq!(
        tm.mode() & 0o7777,
        0o755,
        "the root takes the source mode, not the 0700 it started with"
    );
    for (dir, mode) in [("a", 0o555), ("narrow", 0o711), ("ro", 0o500)] {
        assert_eq!(
            fs::metadata(t.join(dir)).unwrap().mode() & 0o7777,
            mode,
            "{dir} is never wider or narrower"
        );
    }
    assert_eq!(fs::read(t.join("ro/file")).unwrap(), b"r");
    assert_eq!(fs::read(t.join("a/b/f")).unwrap(), b"hi");
    let (f, h) = (
        fs::metadata(t.join("a/b/f")).unwrap(),
        fs::metadata(t.join("a/h")).unwrap(),
    );
    assert_eq!(
        (f.dev(), f.ino()),
        (h.dev(), h.ino()),
        "hard links stay linked"
    );
    assert_eq!(f.nlink(), 2);
    assert_ne!(
        f.ino(),
        fs::metadata(s.join("a/b/f")).unwrap().ino(),
        "the copy is independent"
    );
    assert_eq!(f.mode() & 0o7777, 0o4755);
    assert_eq!(
        xattr(&t.join("a/b/f"), "user.k").as_deref(),
        Some(&b"v"[..])
    );
    let src = fs::metadata(s.join("a/b/f")).unwrap();
    assert_eq!((f.mtime(), f.mtime_nsec()), (src.mtime(), src.mtime_nsec()));
    assert_eq!(
        fs::read_link(t.join("l")).unwrap(),
        Path::new("/etc/passwd")
    );
    assert!(fs::symlink_metadata(t.join("ld")).unwrap().is_symlink());
    assert!(
        fs::symlink_metadata(t.join("p"))
            .unwrap()
            .file_type()
            .is_fifo()
    );
    assert_eq!(fs::metadata(t.join("p")).unwrap().mode() & 0o777, 0o640);
    assert_eq!(fs::metadata(t.join("a")).unwrap().mode() & 0o777, 0o555);

    for dir in [&s, &t] {
        for name in ["a", "ro"] {
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

#[test]
fn copy_fails_on_a_directory_the_owner_cannot_read() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (s, t) = (d.path().join("s"), d.path().join("t"));
    fs::create_dir_all(s.join("closed")).unwrap();
    fs::create_dir_all(&t).unwrap();
    fs::set_permissions(&t, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(s.join("closed"), fs::Permissions::from_mode(0o0)).unwrap();
    assert_ne!(copy(&s, &t), 0);
    assert!(
        !t.join("closed").exists()
            || fs::metadata(t.join("closed")).unwrap().mode() & 0o777 == 0o700
    );
    fs::set_permissions(s.join("closed"), fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn copy_refuses_a_destination_that_is_not_empty() {
    let d = tempfile::tempdir().unwrap();
    let (s, t) = (d.path().join("s"), d.path().join("t"));
    fs::create_dir_all(&s).unwrap();
    fs::create_dir_all(&t).unwrap();
    fs::set_permissions(&t, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(t.join("x"), "keep").unwrap();
    assert_ne!(copy(&s, &t), 0);
    assert_eq!(fs::read(t.join("x")).unwrap(), b"keep");
}

#[test]
fn copy_fails_instead_of_dropping_an_unreadable_file() {
    // Root reads everything, so only a non-root owner can show the failure.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (s, t) = (d.path().join("s"), d.path().join("t"));
    fs::create_dir_all(&s).unwrap();
    fs::create_dir_all(&t).unwrap();
    fs::set_permissions(&t, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(s.join("secret"), "x").unwrap();
    fs::set_permissions(s.join("secret"), fs::Permissions::from_mode(0o0)).unwrap();
    assert_ne!(copy(&s, &t), 0);
    assert_eq!(fs::read(s.join("secret")).unwrap_or_default(), b"");
}

#[test]
fn a_replaced_entry_fails_the_descriptor_check() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("f"), "old").unwrap();
    let dir = openat(CWD, d.path(), DIR_FLAGS, Mode::empty()).unwrap();
    let st = statat(&dir, "f", AtFlags::SYMLINK_NOFOLLOW).unwrap();
    fs::write(d.path().join("g"), "new").unwrap();
    fs::rename(d.path().join("g"), d.path().join("f")).unwrap();
    let fd = openat(&dir, "f", OFlags::RDONLY | OFlags::NOFOLLOW, Mode::empty()).unwrap();
    assert!(same(&fd, &st, OsStr::new("f")).is_err());
}

#[test]
fn copy_refuses_a_destination_that_is_not_0700() {
    let d = tempfile::tempdir().unwrap();
    let (s, t) = (d.path().join("s"), d.path().join("t"));
    fs::create_dir_all(&s).unwrap();
    fs::create_dir_all(&t).unwrap();
    fs::set_permissions(&t, fs::Permissions::from_mode(0o755)).unwrap();
    assert_ne!(copy(&s, &t), 0);
}

fn outside_file(dir: &Path) -> (std::path::PathBuf, (u32, i64)) {
    let outside = dir.join("outside");
    fs::write(&outside, "keep").unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o644)).unwrap();
    let m = fs::metadata(&outside).unwrap();
    (outside, (m.mode(), m.mtime()))
}

#[test]
fn a_swapped_destination_name_cannot_redirect_attributes_of_a_file() {
    let d = tempfile::tempdir().unwrap();
    let (outside, before) = outside_file(d.path());
    let dir = openat(CWD, d.path(), DIR_FLAGS, Mode::empty()).unwrap();
    let fd = openat(
        &dir,
        "f",
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
        Mode::RUSR | Mode::WUSR,
    )
    .unwrap();
    fs::rename(d.path().join("f"), d.path().join("moved")).unwrap();
    symlink(&outside, d.path().join("f")).unwrap();
    let model = d.path().join("model");
    fs::write(&model, "m").unwrap();
    fs::set_permissions(&model, fs::Permissions::from_mode(0o755)).unwrap();
    File::options()
        .write(true)
        .open(&model)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1000))
        .unwrap();
    let st = statat(CWD, &model, AtFlags::SYMLINK_NOFOLLOW).unwrap();
    attributes(Node::Fd(&fd), Node::Fd(&fd), &st).unwrap();
    let m = fs::metadata(&outside).unwrap();
    assert_eq!(
        (m.mode(), m.mtime()),
        before,
        "the file outside the copy is untouched"
    );
    let moved = fs::metadata(d.path().join("moved")).unwrap();
    assert_eq!(
        (moved.mode() & 0o777, moved.mtime()),
        (0o755, 1000),
        "the open file got them"
    );
}

#[test]
fn a_special_file_swapped_for_a_symlink_fails_without_touching_the_target() {
    let d = tempfile::tempdir().unwrap();
    let (outside, before) = outside_file(d.path());
    let model = d.path().join("model");
    mkfifo(&model);
    let st = statat(CWD, &model, AtFlags::SYMLINK_NOFOLLOW).unwrap();
    let dir = openat(CWD, d.path(), DIR_FLAGS, Mode::empty()).unwrap();
    symlink(&outside, d.path().join("p")).unwrap();
    let probe = openat(CWD, &model, OFlags::PATH | OFlags::NOFOLLOW, Mode::empty()).unwrap();
    assert!(
        attributes(
            Node::Entry(&dir, OsStr::new("model")),
            Node::Entry(&dir, OsStr::new("p")),
            &st
        )
        .is_err()
    );
    drop(probe);
    let m = fs::metadata(&outside).unwrap();
    assert_eq!((m.mode(), m.mtime()), before);
}
