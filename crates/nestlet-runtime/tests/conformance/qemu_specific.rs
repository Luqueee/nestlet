use std::net::SocketAddrV4;

/// The backend's own diagnostic for a forward whose host port is taken (passt's wording).
pub(crate) fn assert_forward_collision(cause: &str, collision: SocketAddrV4) {
    assert!(
        cause.contains(&format!(
            "Listen failed for HOST TCP port {}/{}",
            collision.ip(),
            collision.port()
        )),
        "{cause}"
    );
}
