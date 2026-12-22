use std::{
    ffi::OsString,
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink},
    path::Path,
};

use super::*;

const LIFECYCLE_DIR: &str = "NESTLET_SHARE_LIFECYCLE_DIR";

#[test]
#[ignore = "requires a packaged engine with patched virtiofsd; set NESTLET_TEST_ENGINE_DIR"]
fn owned_share_uses_verified_child_and_anonymous_connected_endpoint() {
    use sha2::{Digest, Sha256};
    use std::sync::Arc;

    let engine_dir = PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
    let manifest = fs::read(engine_dir.join("MANIFEST.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let engine = crate::VerifiedEngine::open(
        &engine_dir,
        value["version"].as_str().unwrap(),
        Sha256::digest(&manifest).into(),
        1 << 32,
    )
    .unwrap();
    let storage = Arc::new(crate::RuntimeStorage::new(1 << 30).unwrap());
    let owner = storage.process_owner().unwrap();
    engine
        .install_engine(&owner, Path::new("/verified-engine"))
        .unwrap();
    let source = tempfile::tempdir().unwrap();
    let mut share = Share::start_owned(
        &owner,
        OwnedShareSpec {
            owner: rustix::process::geteuid().as_raw(),
            source: source.path(),
            read_only: false,
            guest_uid: 1000,
            guest_gid: 1000,
            virtiofsd: Path::new("/verified-engine/bin/virtiofsd"),
            timeout: Duration::from_secs(30),
        },
    )
    .unwrap();
    let nestlet_vmm::FilesystemSocket::Connected(endpoint) = share.take_endpoint().unwrap() else {
        panic!("owned share used a filesystem socket");
    };
    let mut stream = endpoint.lock().unwrap().take().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(&[1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0])
        .unwrap();
    let mut reply = [0; 20];
    stream.read_exact(&mut reply).unwrap();
    assert_eq!(&reply[..12], &[1, 0, 0, 0, 5, 0, 0, 0, 8, 0, 0, 0]);
    share.stop_owned(Duration::from_secs(5)).unwrap();
    assert!(!share.is_alive().unwrap());
    assert!(fs::read_dir(source.path()).unwrap().next().is_none());
}

#[test]
#[ignore = "requires a rebuilt engine with patched virtiofsd; set NESTLET_TEST_ENGINE_DIR"]
fn real_virtiofsd_connected_streams_are_isolated_and_close() {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::net::{UnixListener, UnixStream},
    };

    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn query(stream: &mut UnixStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        // VHOST_USER_GET_FEATURES, protocol version 1, empty payload.
        stream.write_all(&[1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0])?;
        let mut reply = [0; 20];
        stream.read_exact(&mut reply)?;
        if reply[..12] != [1, 0, 0, 0, 5, 0, 0, 0, 8, 0, 0, 0] {
            return Err(io::Error::other("invalid vhost-user features reply"));
        }
        Ok(())
    }

    fn launch(program: &Path, root: &Path) -> (ChildGuard, UnixStream) {
        let (client, server) = UnixStream::pair().unwrap();
        let fd = server.as_raw_fd();
        let mut command = Command::new(program);
        command
            .arg(format!("--connected-fd={fd}"))
            .arg(format!("--shared-dir={}", root.display()))
            .args(["--sandbox=namespace", "--seccomp=none"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = ChildGuard(command.spawn().unwrap());
        drop(server);
        (child, client)
    }

    let engine = PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
    let virtiofsd = engine.join("bin/virtiofsd");
    let root = tempfile::tempdir().unwrap();
    let (mut first, mut a) = launch(&virtiofsd, root.path());
    let (mut second, mut b) = launch(&virtiofsd, root.path());
    query(&mut a).unwrap();
    b.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    assert!(
        matches!(b.read(&mut [0]), Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut))
    );
    query(&mut b).unwrap();
    drop(a);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = first.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "virtiofsd did not exit after disconnect"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(second.0.try_wait().unwrap().is_none());
    query(&mut b).unwrap();

    let socket = root.path().join("ordinary.sock");
    let child = Command::new(&virtiofsd)
        .arg(format!("--socket-path={}", socket.display()))
        .arg(format!("--shared-dir={}", root.path().display()))
        .args(["--sandbox=namespace", "--seccomp=none"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut ordinary = ChildGuard(child);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut client = loop {
        match UnixStream::connect(&socket) {
            Ok(client) => break client,
            Err(error) => {
                assert!(
                    ordinary.0.try_wait().unwrap().is_none(),
                    "ordinary virtiofsd exited: {error}"
                );
                assert!(
                    Instant::now() < deadline,
                    "ordinary virtiofsd did not listen: {error}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    };
    query(&mut client).unwrap();

    let reject = |fd: std::os::fd::RawFd| {
        let mut command = Command::new(&virtiofsd);
        command
            .arg(format!("--connected-fd={fd}"))
            .arg(format!("--shared-dir={}", root.path().display()))
            .args(["--sandbox=none", "--seccomp=none"])
            .stdin(Stdio::null());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Invalid connected vhost-user socket")
        );
    };
    let file = File::open(root.path()).unwrap();
    reject(file.as_raw_fd());
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    reject(tcp.as_raw_fd());
    let listener_path = root.path().join("listener.sock");
    let listener = UnixListener::bind(&listener_path).unwrap();
    reject(listener.as_raw_fd());
    let listener_fd = listener.as_raw_fd();
    let mut command = Command::new(&virtiofsd);
    command
        .arg(format!("--fd={listener_fd}"))
        .arg(format!("--shared-dir={}", root.path().display()))
        .args(["--sandbox=namespace", "--seccomp=none"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(listener_fd, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut inherited_listener = ChildGuard(command.spawn().unwrap());
    drop(listener);
    let mut client = UnixStream::connect(&listener_path).unwrap();
    query(&mut client).unwrap();
    assert!(inherited_listener.0.try_wait().unwrap().is_none());

    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    assert!(fd >= 0);
    let unconnected = unsafe { File::from_raw_fd(fd) };
    reject(unconnected.as_raw_fd());
}

fn process_alive(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        !stat
            .rsplit(')')
            .next()
            .unwrap_or("")
            .trim_start()
            .starts_with('Z')
    })
}

fn wait_for_pid(path: &Path) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(pid) = fs::read_to_string(path).ok().and_then(|s| s.parse().ok()) {
            return pid;
        }
        assert!(Instant::now() < deadline, "process did not publish its pid");
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_gone(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_alive(pid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    !process_alive(pid)
}

fn lifecycle_command(test: &str, dir: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", test, "--nocapture"])
        .env(LIFECYCLE_DIR, dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[test]
fn lifecycle_worker_process() {
    let Some(dir) = std::env::var_os(LIFECYCLE_DIR).map(PathBuf::from) else {
        return;
    };
    let args: Vec<OsString> = vec![
        rustix::process::geteuid().as_raw().to_string().into(),
        "0".into(),
        "0".into(),
        "0".into(),
        "0".into(),
        dir.join("virtiofsd").into(),
        dir.join("socket").into(),
        dir.clone().into(),
    ];
    let result = share_worker(&args);
    assert!(
        result.is_err(),
        "the pre-existing marker must refuse startup"
    );
}

#[test]
fn lifecycle_host_process() {
    let Some(dir) = std::env::var_os(LIFECYCLE_DIR).map(PathBuf::from) else {
        return;
    };
    let command = lifecycle_command("shared_volume::tests::lifecycle_worker_process", &dir);
    let mut worker = spawn_owned(command).unwrap();
    fs::write(dir.join("worker-pid"), worker.id().to_string()).unwrap();
    let _ = worker.wait();
}

fn lifecycle_fixture() -> (tempfile::TempDir, std::os::unix::net::UnixListener) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("virtiofsd");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s' $$ > '{}'\nprintf '%s\\n' 'Waiting for vhost-user socket connection' >&2\nexec /bin/sleep 300\n",
            dir.path().join("virtiofsd-pid").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = std::os::unix::net::UnixListener::bind(dir.path().join("socket")).unwrap();
    (dir, socket)
}

#[test]
fn owned_worker_and_virtiofsd_die_when_host_is_killed() {
    let (dir, _socket) = lifecycle_fixture();
    let mut host = lifecycle_command("shared_volume::tests::lifecycle_host_process", dir.path())
        .spawn()
        .unwrap();
    let worker = wait_for_pid(&dir.path().join("worker-pid"));
    let virtiofsd = wait_for_pid(&dir.path().join("virtiofsd-pid"));
    host.kill().unwrap();
    host.wait().unwrap();
    let worker_gone = wait_gone(worker);
    let virtiofsd_gone = wait_gone(virtiofsd);
    if !worker_gone {
        unsafe { libc::kill(worker as libc::pid_t, libc::SIGKILL) };
    }
    if !virtiofsd_gone {
        unsafe { libc::kill(virtiofsd as libc::pid_t, libc::SIGKILL) };
    }
    assert!(worker_gone, "worker survived its host");
    assert!(virtiofsd_gone, "virtiofsd survived its worker");
}

#[test]
fn failed_ready_marker_kills_and_reaps_virtiofsd() {
    let (dir, _socket) = lifecycle_fixture();
    fs::create_dir(dir.path().join("ready")).unwrap();
    let mut worker =
        lifecycle_command("shared_volume::tests::lifecycle_worker_process", dir.path())
            .spawn()
            .unwrap();
    let virtiofsd = wait_for_pid(&dir.path().join("virtiofsd-pid"));
    assert!(worker.wait().unwrap().success());
    let gone = wait_gone(virtiofsd);
    if !gone {
        unsafe { libc::kill(virtiofsd as libc::pid_t, libc::SIGKILL) };
    }
    assert!(gone, "virtiofsd survived failed startup");
}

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
