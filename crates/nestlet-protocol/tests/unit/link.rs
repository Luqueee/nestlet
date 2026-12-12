use super::*;

#[test]
fn crc32_iso_hdlc_check_value() {
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
}

#[test]
fn duplicate_data_is_acknowledged_twice() {
    let mut core = Core::new(true, None, Duration::from_millis(10));
    core.push_input(&frame(RESET, 42, &[]));
    core.poll_transmit(Instant::now());
    let data = frame(DATA, 0, b"hello");
    core.push_input(&data);
    core.push_input(&data);
    assert_eq!(core.take_delivered(), b"hello");
    assert_eq!(core.poll_transmit(Instant::now()), Some(frame(ACK, 0, &[])));
    assert_eq!(core.poll_transmit(Instant::now()), Some(frame(ACK, 0, &[])));
}

#[test]
fn garbage_and_truncated_frame_resynchronize() {
    let mut core = Core::new(true, None, Duration::from_millis(10));
    core.push_input(&frame(RESET, 1, &[]));
    core.push_input(b"garbage\x7e\x01\x02\x7e");
    let first = frame(DATA, 0, b"first");
    core.push_input(&first);
    let partial = frame(DATA, 1, &[7; 1024]);
    core.push_input(&partial[..20]);
    core.push_input(&frame(DATA, 1, b"second"));
    assert_eq!(core.take_delivered(), b"firstsecond");
}

#[test]
fn escaped_binary_and_embedded_frames_are_data() {
    let mut core = Core::new(true, None, Duration::from_millis(10));
    core.push_input(&frame(RESET, 1, &[]));
    let embedded_reset = frame(RESET, 99, &[]);
    let embedded_data = frame(DATA, 0, b"nested");
    let mut seed = 0x1234_5678u32;
    let mut payload = Vec::new();
    for _ in 0..800 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        payload.push(match seed % 3 {
            0 => FLAG,
            1 => ESC,
            _ => seed as u8,
        });
    }
    payload.extend_from_slice(&embedded_reset);
    payload.extend_from_slice(&embedded_data);
    let encoded = frame(DATA, 0, &payload);
    for chunk in encoded.chunks(7) {
        core.push_input(chunk);
    }
    core.push_input(&encoded);
    assert_eq!(core.take_delivered(), payload);
    assert_eq!(core.session, Some(1));
    assert_eq!(core.expected, 1);
}

#[test]
fn invalid_escape_and_oversize_are_discarded_until_flag() {
    let mut core = Core::new(true, None, Duration::from_millis(10));
    core.push_input(&frame(RESET, 1, &[]));
    core.push_input(&[FLAG, 1, ESC, FLAG]);
    core.push_input(&[1; MAX + BODY_OVERHEAD + 1]);
    let data = frame(DATA, 0, b"valid");
    // The leading flag terminates the oversize body and starts the next frame.
    core.push_input(&data);
    assert_eq!(core.take_delivered(), b"valid");
}

#[test]
fn reset_discards_old_session_and_same_reset_preserves_it() {
    let mut core = Core::new(true, None, Duration::from_millis(10));
    core.push_input(&frame(RESET, 1, &[]));
    core.push_input(&frame(DATA, 0, b"old"));
    core.send(b"outstanding", Instant::now());
    core.push_input(&frame(RESET, 2, &[]));
    assert!(core.take_delivered().is_empty());
    assert!(core.flight.is_none());
    core.push_input(&frame(DATA, 0, b"new"));
    core.push_input(&frame(RESET, 2, &[]));
    core.push_input(&frame(DATA, 1, b" session"));
    assert_eq!(core.take_delivered(), b"new session");
}

#[tokio::test]
async fn connect_times_out_without_guest() {
    let (host, _other) = tokio::io::duplex(4096);
    let config = Config {
        retransmit: Duration::from_millis(2),
        connect_timeout: Duration::from_millis(20),
    };
    assert_eq!(
        connect(host, config).await.unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
}

async fn mangle<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(mut r: R, mut w: W, mut seed: u32) {
    loop {
        let mut byte = [0; 1];
        loop {
            if r.read_exact(&mut byte).await.is_err() {
                return;
            }
            if byte[0] == FLAG {
                break;
            }
        }
        let mut packet = vec![FLAG];
        loop {
            if r.read_exact(&mut byte).await.is_err() {
                return;
            }
            packet.push(byte[0]);
            if byte[0] == FLAG {
                break;
            }
        }
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        match seed % 100 {
            0..=2 => continue,
            3..=5 => {
                let index = 1 + (seed as usize % (packet.len() - 2));
                packet[index] ^= 0x40;
            }
            _ => {}
        }
        if w.write_all(&packet).await.is_err() {
            return;
        }
    }
}

#[tokio::test]
async fn lossy_bidirectional_transfer() {
    let (host, left) = tokio::io::duplex(4096);
    let (right, guest) = tokio::io::duplex(4096);
    let (lr, lw) = tokio::io::split(left);
    let (rr, rw) = tokio::io::split(right);
    tokio::spawn(mangle(lr, rw, 0x12345678));
    tokio::spawn(mangle(rr, lw, 0x87654321));
    let config = Config {
        retransmit: Duration::from_millis(2),
        connect_timeout: Duration::from_secs(2),
    };
    let mut sessions = listen(guest, config);
    let mut host = connect(host, config).await.unwrap();
    let mut guest = sessions.next().await.unwrap();
    let mut seed = 0xabcdef01u32;
    let mut bytes = || {
        (0..256 * 1024)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect::<Vec<_>>()
    };
    let a = bytes();
    let b = bytes();
    let (mut hr, mut hw) = tokio::io::split(&mut host);
    let (mut gr, mut gw) = tokio::io::split(&mut guest);
    let mut got_a = vec![0; a.len()];
    let mut got_b = vec![0; b.len()];
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            hw.write_all(&a),
            gw.write_all(&b),
            gr.read_exact(&mut got_a),
            hr.read_exact(&mut got_b)
        )
        .unwrap();
    })
    .await
    .unwrap();
    assert_eq!(got_a, a);
    assert_eq!(got_b, b);
}

#[tokio::test]
async fn reset_replaces_guest_stream() {
    let (mut peer, device) = tokio::io::duplex(4096);
    let mut sessions = listen(device, Config::default());
    peer.write_all(&frame(RESET, 1, &[])).await.unwrap();
    let mut old = sessions.next().await.unwrap();
    peer.write_all(&frame(DATA, 0, b"old")).await.unwrap();
    old.write_all(b"old outgoing").await.unwrap();
    let partial = frame(DATA, 1, &[9; 1024]);
    peer.write_all(&partial[..20]).await.unwrap();
    let mut new = tokio::time::timeout(Config::default().retransmit, async {
        peer.write_all(&frame(RESET, 2, &[])).await.unwrap();
        sessions.next().await.unwrap()
    })
    .await
    .unwrap();
    let mut discard = Vec::new();
    tokio::time::timeout(Duration::from_secs(1), old.read_to_end(&mut discard))
        .await
        .unwrap()
        .unwrap();
    peer.write_all(&frame(RESET, 2, &[])).await.unwrap();
    peer.write_all(&frame(DATA, 0, b"fresh")).await.unwrap();
    let mut received = [0; 5];
    tokio::time::timeout(Duration::from_secs(1), new.read_exact(&mut received))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&received, b"fresh");
    assert!(
        tokio::time::timeout(Duration::from_millis(20), sessions.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn delayed_guest_and_bidirectional_data() {
    let (host, guest) = tokio::io::duplex(4096);
    let config = Config {
        retransmit: Duration::from_millis(5),
        connect_timeout: Duration::from_secs(2),
    };
    let host = tokio::spawn(connect(host, config));
    tokio::time::sleep(Duration::from_millis(30)).await;
    let mut sessions = listen(guest, config);
    let mut guest = sessions.next().await.unwrap();
    let mut host = host.await.unwrap().unwrap();
    let a: Vec<u8> = (0..256 * 1024).map(|i| (i * 37) as u8).collect();
    let b: Vec<u8> = (0..256 * 1024).map(|i| (i * 71) as u8).collect();
    let (mut hr, mut hw) = tokio::io::split(&mut host);
    let (mut gr, mut gw) = tokio::io::split(&mut guest);
    let mut received_a = vec![0; a.len()];
    let mut received_b = vec![0; b.len()];
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            hw.write_all(&a),
            gw.write_all(&b),
            gr.read_exact(&mut received_a),
            hr.read_exact(&mut received_b)
        )
        .unwrap();
    })
    .await
    .unwrap();
    assert_eq!(received_a, a);
    assert_eq!(received_b, b);
}
