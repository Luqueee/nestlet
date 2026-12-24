use super::*;

#[tokio::test]
async fn control_socket_requires_private_directory_and_never_replaces_a_listener() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(bind(&path).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(!path.exists());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let _listener = bind(&path).unwrap();
    let info = fs::symlink_metadata(&path).unwrap();
    assert_eq!(info.mode() & 0o7777, 0o600);
    assert_eq!(bind(&path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    assert_eq!(fs::symlink_metadata(&path).unwrap().ino(), info.ino());
}

#[test]
fn only_the_hosts_own_user_may_connect() {
    let host = Admission::User(1000);
    assert!(peer_allowed(Some(1000), host));
    assert!(!peer_allowed(Some(1001), host));
    assert!(!peer_allowed(Some(0), host), "root is not special");
    assert!(
        !peer_allowed(None, host),
        "unreadable credentials are refused"
    );
    assert!(peer_allowed(Some(0), Admission::User(0)));
}

#[test]
fn a_system_host_serves_every_user_it_can_identify() {
    assert!(peer_allowed(Some(0), Admission::Anyone));
    assert!(peer_allowed(Some(1000), Admission::Anyone));
    assert!(!peer_allowed(None, Admission::Anyone));
}

#[tokio::test]
async fn a_peer_of_another_user_is_closed_before_a_request() {
    use tokio::io::AsyncReadExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let own = nestlet_vmm::sys::user_id();

    // The host's own user: the connection reaches the server.
    let mut served = std::pin::pin!(admit(
        UnixListenerStream::new(listener),
        Admission::User(own)
    ));
    let mut client = UnixStream::connect(&path).await.unwrap();
    assert!(served.next().await.unwrap().is_ok());
    drop(client);

    // Another user (the host believes it runs as someone else): the stream drops the connection,
    // the client sees the end of the stream, and nothing is yielded to the server.
    let listener = UnixListener::bind(dir.path().join("other.sock")).unwrap();
    let mut served = std::pin::pin!(admit(
        UnixListenerStream::new(listener),
        Admission::User(own + 1)
    ));
    client = UnixStream::connect(dir.path().join("other.sock"))
        .await
        .unwrap();
    let nothing = tokio::time::timeout(Duration::from_millis(300), served.next()).await;
    assert!(nothing.is_err(), "no connection may reach the server");
    let mut byte = [0u8; 1];
    assert_eq!(
        client.read(&mut byte).await.unwrap(),
        0,
        "the host closed it"
    );
}

#[cfg(target_os = "linux")]
fn env_value(value: &str) -> Option<std::ffi::OsString> {
    Some(value.into())
}

#[test]
fn a_foreground_bind_over_a_held_socket_says_who_may_hold_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let _held = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let error = bind(&path).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
    let holder = if cfg!(target_os = "macos") {
        "nestlet daemon stop"
    } else {
        "systemd holds it"
    };
    assert!(error.to_string().contains(holder), "{error}");
}

#[tokio::test]
async fn a_socket_path_too_long_for_the_system_is_refused_with_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let deep = dir.path().join("d".repeat(100));
    fs::create_dir(&deep).unwrap();
    fs::set_permissions(&deep, fs::Permissions::from_mode(0o700)).unwrap();
    let path = deep.join("host.sock");
    let error = bind(&path).unwrap_err().to_string();
    assert!(error.contains(path.to_str().unwrap()), "{error}");
    let limit = (sys::SOCKET_PATH_BYTES - 1).to_string();
    assert!(error.contains(&limit), "{error}");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_socket_a_killed_host_left_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    let _listener = bind(&path).unwrap();
    std::os::unix::net::UnixStream::connect(&path).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn an_inherited_socket_is_adopted_only_for_this_process_and_one_descriptor() {
    use std::os::fd::{AsRawFd, IntoRawFd};
    let dir = tempfile::tempdir().unwrap();
    let pid = std::process::id();
    let bound = |name: &str| std::os::unix::net::UnixListener::bind(dir.path().join(name)).unwrap();

    // No variables: nothing is meant for this process.
    assert!(adopt_listener(None, None, pid, 3).unwrap().is_none());
    // Another process's socket is neither adopted nor an error; the descriptor stays untouched.
    let other = bound("other.sock");
    let fd = other.as_raw_fd();
    assert!(
        adopt_listener(env_value(&(pid + 1).to_string()), env_value("1"), pid, fd)
            .unwrap()
            .is_none()
    );
    assert!(
        adopt_listener(env_value("junk"), env_value("1"), pid, fd)
            .unwrap()
            .is_none()
    );
    // No descriptors, or more than one, for this process.
    assert!(
        adopt_listener(env_value(&pid.to_string()), env_value("0"), pid, fd)
            .unwrap()
            .is_none()
    );
    for fds in ["2", "x", ""] {
        let error =
            adopt_listener(env_value(&pid.to_string()), env_value(fds), pid, fd).unwrap_err();
        assert!(error.to_string().contains("LISTEN_FDS"), "{error}");
    }

    // Not a listening Unix stream socket: a file, a datagram socket, a connected stream.
    let file = fs::File::open(dir.path()).unwrap();
    let datagram = std::os::unix::net::UnixDatagram::bind(dir.path().join("d.sock")).unwrap();
    let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    for fd in [
        file.as_raw_fd(),
        datagram.as_raw_fd(),
        stream.as_raw_fd(),
        999,
    ] {
        let error =
            adopt_listener(env_value(&pid.to_string()), env_value("1"), pid, fd).unwrap_err();
        assert!(
            error.to_string().contains("listening Unix stream socket"),
            "{error}"
        );
    }

    // A listening socket is adopted, close-on-exec and non-blocking.
    let listener = adopt_listener(
        env_value(&pid.to_string()),
        env_value("1"),
        pid,
        other.into_raw_fd(),
    )
    .unwrap()
    .expect("adopted");
    // SAFETY: plain flag read on a descriptor the listener owns.
    assert_ne!(
        unsafe { libc::fcntl(listener.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
        0
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn a_system_socket_is_open_to_everyone_in_a_directory_only_its_owner_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.sock");
    // The directory must be exactly the mode a system host promises, not the private one.
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        bind_with(&path, 0o755, 0o666).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let _listener = bind_with(&path, 0o755, 0o666).unwrap();
    assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o7777, 0o666);
}
