use std::net::{Ipv4Addr, SocketAddrV4};

pub(crate) fn assert_forward_collision(cause: &str, collision: SocketAddrV4, guest: Ipv4Addr) {
    assert!(
        cause.contains(&format!(
            "Could not set up host forwarding rule 'tcp:{collision}-{guest}:8080'"
        )),
        "{cause}"
    );
}
