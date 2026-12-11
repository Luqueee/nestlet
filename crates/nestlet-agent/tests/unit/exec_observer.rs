use super::*;

fn kernel() -> libc::sockaddr_nl {
    let mut address: libc::sockaddr_nl = unsafe { zeroed() };
    address.nl_family = libc::AF_NETLINK as u16;
    address
}

fn message(kind: u32) -> [u8; MESSAGE] {
    let mut data = [0; MESSAGE];
    put_u32(&mut data, 0, MESSAGE as u32);
    put_u16(&mut data, 4, libc::NLMSG_DONE as u16);
    put_u32(&mut data, HEADER, 1);
    put_u32(&mut data, HEADER + 4, 1);
    put_u16(&mut data, HEADER + 16, EVENT as u16);
    put_u32(&mut data, HEADER + CONNECTOR, kind);
    data
}

#[test]
fn parses_kernel_exec_and_ack() {
    let mut data = message(PROC_EXEC);
    let timestamp = 123456789u64;
    data[HEADER + CONNECTOR + 8..HEADER + CONNECTOR + 16].copy_from_slice(&timestamp.to_ne_bytes());
    put_u32(&mut data, HEADER + CONNECTOR + 16, 123);
    put_u32(&mut data, HEADER + CONNECTOR + 20, 123);
    assert_eq!(
        parse(&data, &kernel(), 0).unwrap(),
        Event::Exec {
            timestamp,
            pid: 123,
            tgid: 123
        }
    );
    let mut data = message(0);
    put_u32(&mut data, HEADER + CONNECTOR + 4, u32::MAX);
    put_u32(&mut data, HEADER + 8, 99);
    put_u32(&mut data, HEADER + 12, 100);
    put_u32(&mut data, HEADER + CONNECTOR + 16, libc::EPERM as u32);
    assert_eq!(
        parse(&data, &kernel(), 0).unwrap(),
        Event::Ack {
            sequence: 99,
            ack: 100,
            error: libc::EPERM as u32
        }
    );
}

#[test]
fn matches_only_the_reserved_pid_after_the_barrier() {
    let event = Event::Exec {
        timestamp: 100,
        pid: 123,
        tgid: 123,
    };
    assert!(matches_exec(&event, 123, 99));
    assert!(!matches_exec(&event, 123, 100));
    assert!(!matches_exec(&event, 123, 101));
    assert!(!matches_exec(&event, 124, 99));
    assert!(!matches_exec(
        &Event::Exec {
            timestamp: 101,
            pid: 123,
            tgid: 124
        },
        123,
        99
    ));
}

#[tokio::test]
async fn deadline_without_a_kernel_event_is_uncertain() {
    let mut pair = [0; 2];
    assert_eq!(
        unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
                pair.as_mut_ptr(),
            )
        },
        0
    );
    let first = unsafe { OwnedFd::from_raw_fd(pair[0]) };
    let _peer = unsafe { OwnedFd::from_raw_fd(pair[1]) };
    let observer = ExecObserver {
        socket: unsafe { AsyncFd::register(first) }.unwrap(),
    };
    assert!(!observer.observe(123, 0, Instant::now()).await.unwrap());
}

#[tokio::test]
async fn non_kernel_datagram_cannot_confirm_exec() {
    let mut pair = [0; 2];
    assert_eq!(
        unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
                pair.as_mut_ptr(),
            )
        },
        0
    );
    let first = unsafe { OwnedFd::from_raw_fd(pair[0]) };
    let peer = unsafe { OwnedFd::from_raw_fd(pair[1]) };
    let observer = ExecObserver {
        socket: unsafe { AsyncFd::register(first) }.unwrap(),
    };
    let data = message(PROC_EXEC);
    assert_eq!(
        unsafe { libc::send(peer.as_raw_fd(), data.as_ptr().cast(), data.len(), 0) },
        data.len() as isize
    );
    assert!(
        observer
            .observe(123, 0, Instant::now() + std::time::Duration::from_secs(1))
            .await
            .is_err()
    );
}

#[test]
fn rejects_spoofing_truncation_and_invalid_lengths() {
    let data = message(PROC_EXEC);
    let mut sender = kernel();
    sender.nl_pid = 55;
    assert!(parse(&data, &sender, 0).is_err());
    assert!(parse(&data, &kernel(), libc::MSG_TRUNC).is_err());
    assert!(parse(&data[..MESSAGE - 1], &kernel(), 0).is_err());
    for (offset, value) in [(0, 0), (12, 7), (HEADER, 2), (HEADER + 4, 2)] {
        let mut bad = data;
        put_u32(&mut bad, offset, value);
        assert!(parse(&bad, &kernel(), 0).is_err());
    }
    let mut bad = data;
    put_u16(&mut bad, HEADER + 16, 39);
    assert!(parse(&bad, &kernel(), 0).is_err());
}
