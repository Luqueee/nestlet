use std::net::SocketAddrV4;

/// The backend's own diagnostic for a forward whose host port is taken: the wording of passt, or
/// of nestlet-net where the harness uses it.
pub(crate) fn assert_forward_collision(cause: &str, collision: SocketAddrV4) {
    let wording = if std::env::var_os("NESTLET_TEST_NETWORK_HELPER").is_some() {
        let cause = if cfg!(windows) {
            "Only one usage of each socket address"
        } else {
            "address already in use"
        };
        format!("listen tcp {collision}: bind: {cause}")
    } else {
        format!(
            "Listen failed for HOST TCP port {}/{}",
            collision.ip(),
            collision.port()
        )
    };
    assert!(cause.contains(&wording), "{cause}");
}
