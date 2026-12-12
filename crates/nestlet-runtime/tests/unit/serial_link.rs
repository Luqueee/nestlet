use super::*;
use nestlet_protocol::{READY, TRANSITION};
use std::io::{Read, Write};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fast() -> link::Config {
    link::Config {
        retransmit: Duration::from_millis(20),
        connect_timeout: Duration::from_millis(400),
    }
}

#[test]
fn a_guest_behind_the_serial_pipe_looks_like_a_plain_stream() {
    let (host_end, guest_end) = UnixStream::pair().unwrap();
    // The guest agent: listen on its end, say READY, wait for TRANSITION, echo a greeting.
    let guest = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            guest_end.set_nonblocking(true).unwrap();
            let device = tokio::net::UnixStream::from_std(guest_end).unwrap();
            let mut sessions = link::listen(device, fast());
            let mut stream = sessions.next().await.unwrap();
            stream.write_all(READY).await.unwrap();
            let mut seen = vec![0; TRANSITION.len()];
            stream.read_exact(&mut seen).await.unwrap();
            assert_eq!(seen, TRANSITION);
            stream.write_all(b"hello host").await.unwrap();
            // Keep the session open until the host has read everything.
            let mut rest = Vec::new();
            let _ = stream.read_to_end(&mut rest).await;
        });
    });
    let mut stream = bridge(host_end, fast()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut ready = vec![0; READY.len()];
    stream.read_exact(&mut ready).unwrap();
    assert_eq!(ready, READY);
    stream.write_all(TRANSITION).unwrap();
    let mut greeting = [0; 10];
    stream.read_exact(&mut greeting).unwrap();
    assert_eq!(&greeting, b"hello host");
    drop(stream);
    guest.join().unwrap();
}

#[test]
fn a_silent_guest_ends_the_stream_instead_of_hanging() {
    let (host_end, _guest_end) = UnixStream::pair().unwrap();
    let mut stream = bridge(host_end, fast()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut byte = [0; 1];
    assert_eq!(stream.read(&mut byte).unwrap(), 0);
}
