use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use tokio::io::unix::AsyncFd;
use tokio::time::{Instant, timeout_at};

const HEADER: usize = 16;
const CONNECTOR: usize = 20;
const EVENT: usize = 40;
const MESSAGE: usize = HEADER + CONNECTOR + EVENT;
const PROC_EXEC: u32 = 2;

pub(crate) struct ExecObserver {
    socket: AsyncFd<OwnedFd>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_ne_bytes(data[offset..offset + 2].try_into().unwrap())
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn u64_at(data: &[u8], offset: usize) -> u64 {
    u64::from_ne_bytes(data[offset..offset + 8].try_into().unwrap())
}

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_ne_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Ack { sequence: u32, ack: u32, error: u32 },
    Exec { timestamp: u64, pid: u32, tgid: u32 },
    Other,
}

fn matches_exec(event: &Event, pid: u32, barrier: u64) -> bool {
    matches!(event, Event::Exec { timestamp, pid: event_pid, tgid }
        if *event_pid == pid && *tgid == pid && *timestamp > barrier)
}

fn parse(data: &[u8], sender: &libc::sockaddr_nl, flags: i32) -> io::Result<Event> {
    if sender.nl_family != libc::AF_NETLINK as u16 || sender.nl_pid != 0 {
        return Err(invalid("connector message not sent by kernel"));
    }
    if flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 || data.len() != MESSAGE {
        return Err(invalid("truncated or unexpected connector message size"));
    }
    if u32_at(data, 0) as usize != data.len()
        || u16_at(data, 4) != libc::NLMSG_DONE as u16
        || u32_at(data, 12) != 0
        || u32_at(data, HEADER) != 1
        || u32_at(data, HEADER + 4) != 1
        || u16_at(data, HEADER + 16) as usize != EVENT
        || u16_at(data, HEADER + 18) != 0
    {
        return Err(invalid("invalid process connector message"));
    }
    let offset = HEADER + CONNECTOR;
    match u32_at(data, offset) {
        0 => Ok(Event::Ack {
            sequence: u32_at(data, HEADER + 8),
            ack: u32_at(data, HEADER + 12),
            error: u32_at(data, offset + 16),
        }),
        PROC_EXEC => Ok(Event::Exec {
            timestamp: u64_at(data, offset + 8),
            pid: u32_at(data, offset + 16),
            tgid: u32_at(data, offset + 20),
        }),
        _ => Ok(Event::Other),
    }
}

impl ExecObserver {
    pub(crate) async fn subscribe(deadline: Instant) -> io::Result<Self> {
        // A separate socket and subscription belong to one unreaped child.
        let raw = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                libc::NETLINK_CONNECTOR,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut address: libc::sockaddr_nl = unsafe { zeroed() };
        address.nl_family = libc::AF_NETLINK as u16;
        address.nl_groups = 1;
        if unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&address as *const libc::sockaddr_nl).cast(),
                size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        // This socket is owned exclusively and remains registered until it is dropped.
        let observer = Self {
            socket: unsafe { AsyncFd::register(fd) }.map_err(|e| e.into_parts().1)?,
        };
        // Connector acknowledgements are multicast, so correlate using an unpredictable nonce.
        let mut nonce = [0u8; 8];
        let count =
            unsafe { libc::getrandom(nonce.as_mut_ptr().cast(), nonce.len(), libc::GRND_NONBLOCK) };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if count as usize != nonce.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short subscription nonce",
            ));
        }
        let sequence = u32::from_ne_bytes(nonce[..4].try_into().unwrap());
        let ack = u32::from_ne_bytes(nonce[4..].try_into().unwrap());
        let mut request = [0u8; HEADER + CONNECTOR + 4];
        put_u32(&mut request, 0, request_len());
        put_u16(&mut request, 4, libc::NLMSG_DONE as u16);
        put_u32(&mut request, HEADER, 1);
        put_u32(&mut request, HEADER + 4, 1);
        put_u32(&mut request, HEADER + 8, sequence);
        put_u32(&mut request, HEADER + 12, ack);
        put_u16(&mut request, HEADER + 16, 4);
        put_u32(&mut request, HEADER + CONNECTOR, 1);
        let mut kernel: libc::sockaddr_nl = unsafe { zeroed() };
        kernel.nl_family = libc::AF_NETLINK as u16;
        let sent = unsafe {
            libc::sendto(
                observer.socket.as_raw_fd(),
                request.as_ptr().cast(),
                request.len(),
                0,
                (&kernel as *const libc::sockaddr_nl).cast(),
                size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        if sent as usize != request.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "short connector subscription",
            ));
        }
        loop {
            match observer.receive(deadline).await? {
                // cn_proc's send_msg replaces the ACK sequence with a per-CPU counter.
                Some(Event::Ack { ack: a, error, .. }) if a == ack.wrapping_add(1) => {
                    if error != 0 {
                        return Err(io::Error::from_raw_os_error(error as i32));
                    }
                    return Ok(observer);
                }
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "connector subscription timed out",
                    ));
                }
                _ => {}
            }
        }
    }

    pub(crate) fn barrier() -> io::Result<u64> {
        // timens_offsets describes time_for_children, which can differ from this thread's clock.
        let current = std::fs::read_link("/proc/thread-self/ns/time");
        let children = std::fs::read_link("/proc/thread-self/ns/time_for_children");
        match (current, children) {
            (Ok(current), Ok(children)) if current == children => {
                if std::fs::read_link("/proc/self/ns/time")? != current
                    || std::fs::read_link("/proc/self/ns/time_for_children")? != current
                {
                    return Err(invalid("process and thread time namespaces differ"));
                }
                let offsets = std::fs::read_to_string("/proc/self/timens_offsets")
                    .map_err(|e| io::Error::other(format!("inspect time offsets: {e}")))?;
                let mut found = false;
                for line in offsets.lines() {
                    let mut fields = line.split_whitespace();
                    if fields.next() == Some("monotonic") {
                        if fields.next() != Some("0")
                            || fields.next() != Some("0")
                            || fields.next().is_some()
                        {
                            return Err(invalid("incompatible monotonic time namespace"));
                        }
                        found = true;
                    }
                }
                if !found {
                    return Err(invalid("missing monotonic time namespace offset"));
                }
            }
            (Err(a), Err(b))
                if a.kind() == io::ErrorKind::NotFound && b.kind() == io::ErrorKind::NotFound =>
            {
                // Older kernels without CONFIG_TIME_NS do not expose either link.
                std::fs::read_link("/proc/thread-self/ns/pid")
                    .map_err(|e| io::Error::other(format!("inspect pid namespace: {e}")))?;
                match std::fs::metadata("/proc/self/timens_offsets") {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(io::Error::other(format!(
                            "inspect time offsets metadata: {e}"
                        )));
                    }
                    Ok(_) => return Err(invalid("incomplete time namespace information")),
                }
            }
            _ => {
                return Err(invalid(
                    "current and child time namespaces differ or are unavailable",
                ));
            }
        }
        let mut time: libc::timespec = unsafe { zeroed() };
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let seconds = u64::try_from(time.tv_sec).map_err(|_| invalid("invalid monotonic clock"))?;
        let nanos = u64::try_from(time.tv_nsec).map_err(|_| invalid("invalid monotonic clock"))?;
        seconds
            .checked_mul(1_000_000_000)
            .and_then(|v| v.checked_add(nanos))
            .ok_or_else(|| invalid("monotonic clock overflow"))
    }

    pub(crate) async fn observe(
        &self,
        pid: u32,
        barrier: u64,
        deadline: Instant,
    ) -> io::Result<bool> {
        loop {
            match self.receive(deadline).await? {
                Some(event) if matches_exec(&event, pid, barrier) => return Ok(true),
                Some(_) => {}
                None => return Ok(false),
            }
        }
    }

    async fn receive(&self, deadline: Instant) -> io::Result<Option<Event>> {
        loop {
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let mut ready = match timeout_at(deadline, self.socket.readable()).await {
                Ok(result) => result?,
                Err(_) => return Ok(None),
            };
            match ready.try_io(|socket| {
                let mut data = [0u8; MESSAGE];
                let mut sender: libc::sockaddr_nl = unsafe { zeroed() };
                let mut iov = libc::iovec {
                    iov_base: data.as_mut_ptr().cast(),
                    iov_len: data.len(),
                };
                let mut message: libc::msghdr = unsafe { zeroed() };
                message.msg_name = (&mut sender as *mut libc::sockaddr_nl).cast();
                message.msg_namelen = size_of::<libc::sockaddr_nl>() as libc::socklen_t;
                message.msg_iov = &mut iov;
                message.msg_iovlen = 1;
                let n = unsafe { libc::recvmsg(socket.get_ref().as_raw_fd(), &mut message, 0) };
                if n < 0 {
                    return Err(io::Error::last_os_error());
                }
                if message.msg_namelen as usize != size_of::<libc::sockaddr_nl>() {
                    return Err(invalid("invalid connector sender address"));
                }
                parse(&data[..n as usize], &sender, message.msg_flags)
            }) {
                Ok(result) => return result.map(Some),
                Err(_) => continue,
            }
        }
    }
}

const fn request_len() -> u32 {
    (HEADER + CONNECTOR + 4) as u32
}

#[cfg(test)]
#[path = "../../../tests/unit/exec_observer.rs"]
mod tests;
