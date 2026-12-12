use super::*;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;

#[tokio::test]
async fn bytes_flow_both_ways_and_device_eof_ends_the_stream() {
    let (device, peer) = UnixStream::pair().unwrap();
    let mut app = pump(
        File::from(OwnedFd::from(device)),
        tokio::runtime::Handle::current(),
    );
    let mut peer = peer;

    let sender = std::thread::spawn(move || {
        peer.write_all(b"from device").unwrap();
        let mut echo = [0u8; 8];
        peer.read_exact(&mut echo).unwrap();
        assert_eq!(&echo, b"from app");
        // Dropping the peer closes the device.
    });
    let mut incoming = [0u8; 11];
    app.read_exact(&mut incoming).await.unwrap();
    assert_eq!(&incoming, b"from device");
    app.write_all(b"from app").await.unwrap();
    tokio::task::spawn_blocking(move || sender.join().unwrap())
        .await
        .unwrap();
    let mut rest = Vec::new();
    app.read_to_end(&mut rest).await.unwrap();
    assert!(rest.is_empty());
}

#[test]
fn the_port_is_configured_raw_without_echo_or_flow_control() {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty fills two descriptors we own and close below.
    unsafe {
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null()
            ),
            0
        );
        // Start from a cooked tty with echo and flow control on, like a fresh device.
        let mut tio: libc::termios = std::mem::zeroed();
        libc::tcgetattr(slave, &mut tio);
        tio.c_lflag |= libc::ICANON | libc::ECHO | libc::ISIG;
        tio.c_iflag |= libc::IXON | libc::IXOFF | libc::ICRNL;
        libc::tcsetattr(slave, libc::TCSANOW, &tio);
    }
    configure(slave).unwrap();
    // SAFETY: slave is a valid tty descriptor; the file takes ownership and closes it.
    let slave = unsafe { File::from_raw_fd(slave) };
    let mut tio: libc::termios = unsafe { std::mem::zeroed() };
    unsafe { libc::tcgetattr(slave.as_raw_fd(), &mut tio) };
    assert_eq!(tio.c_lflag & (libc::ICANON | libc::ECHO | libc::ISIG), 0);
    assert_eq!(tio.c_iflag & (libc::IXON | libc::IXOFF | libc::ICRNL), 0);
    assert_eq!(tio.c_cflag & libc::CRTSCTS, 0);
    assert_ne!(tio.c_cflag & libc::CLOCAL, 0);
    assert_eq!((tio.c_cc[libc::VMIN], tio.c_cc[libc::VTIME]), (1, 0));
    unsafe { libc::close(master) };
}
