//! Stop-and-wait byte streams over a lossy serial pipe.
//!
//! Frames are delimited by `0x7e`; their body contains a kind byte, a
//! big-endian sequence, payload, and CRC-32/ISO-HDLC over the preceding body.
//! Body bytes `0x7e` and `0x7d` are escaped as `0x7d` followed by the byte
//! XOR `0x20`. A host retries RESET until acknowledged; each direction then
//! retries one DATA frame until ACK.
//! A new RESET replaces the guest session and closes its previous stream.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::{mpsc, oneshot};

const MAX: usize = 1024;
const BODY_OVERHEAD: usize = 9;
const FLAG: u8 = 0x7e;
const ESC: u8 = 0x7d;
const DATA: u8 = 0;
const ACK: u8 = 1;
const RESET: u8 = 2;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub retransmit: Duration,
    pub connect_timeout: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            retransmit: Duration::from_millis(250),
            connect_timeout: Duration::from_secs(30),
        }
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

fn frame(kind: u8, seq: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(BODY_OVERHEAD + payload.len());
    body.push(kind);
    body.extend_from_slice(&seq.to_be_bytes());
    body.extend_from_slice(payload);
    body.extend_from_slice(&crc32(&body).to_be_bytes());
    let mut out = Vec::with_capacity(body.len() + 2);
    out.push(FLAG);
    for byte in body {
        if byte == FLAG || byte == ESC {
            out.push(ESC);
            out.push(byte ^ 0x20);
        } else {
            out.push(byte);
        }
    }
    out.push(FLAG);
    out
}

struct Core {
    guest: bool,
    session: Option<u32>,
    connected: bool,
    expected: u32,
    next: u32,
    input: Vec<u8>,
    started: bool,
    escaped: bool,
    discard: bool,
    delivered: Vec<u8>,
    controls: VecDeque<Vec<u8>>,
    flight: Option<(u32, Vec<u8>, Instant)>,
    reset_at: Instant,
    retransmit: Duration,
    new_session: bool,
}

impl Core {
    fn new(guest: bool, session: Option<u32>, retransmit: Duration) -> Self {
        Self {
            guest,
            session,
            connected: false,
            expected: 0,
            next: 0,
            input: Vec::new(),
            started: false,
            escaped: false,
            discard: false,
            delivered: Vec::new(),
            controls: VecDeque::new(),
            flight: None,
            reset_at: Instant::now(),
            retransmit,
            new_session: false,
        }
    }

    fn push_input(&mut self, data: &[u8]) {
        for &byte in data {
            if byte == FLAG {
                if self.started
                    && !self.discard
                    && !self.escaped
                    && self.input.len() >= BODY_OVERHEAD
                {
                    let end = self.input.len() - 4;
                    if crc32(&self.input[..end])
                        == u32::from_be_bytes(self.input[end..].try_into().unwrap())
                    {
                        let body = std::mem::take(&mut self.input);
                        let seq = u32::from_be_bytes(body[1..5].try_into().unwrap());
                        self.receive(body[0], seq, &body[5..end]);
                        self.input = body;
                    }
                }
                self.input.clear();
                self.started = true;
                self.escaped = false;
                self.discard = false;
            } else if self.started && !self.discard {
                if self.escaped {
                    self.input.push(byte ^ 0x20);
                    self.escaped = false;
                } else if byte == ESC {
                    self.escaped = true;
                } else {
                    self.input.push(byte);
                }
                if self.input.len() > MAX + BODY_OVERHEAD {
                    self.input.clear();
                    self.discard = true;
                }
            }
        }
    }

    fn receive(&mut self, kind: u8, seq: u32, payload: &[u8]) {
        if self.guest && kind == RESET && payload.is_empty() {
            if self.session != Some(seq) {
                self.session = Some(seq);
                self.connected = true;
                self.expected = 0;
                self.next = 0;
                self.flight = None;
                self.delivered.clear();
                self.controls.clear();
                self.new_session = true;
            }
            self.controls.push_back(frame(ACK, seq, &[]));
            return;
        }
        if !self.guest
            && !self.connected
            && kind == ACK
            && payload.is_empty()
            && self.session == Some(seq)
        {
            self.connected = true;
            return;
        }
        if !self.connected {
            return;
        }
        match kind {
            DATA if seq == self.expected => {
                self.delivered.extend_from_slice(payload);
                self.expected = self.expected.wrapping_add(1);
                self.controls.push_back(frame(ACK, seq, &[]));
            }
            DATA if seq.wrapping_sub(self.expected) > u32::MAX / 2 => {
                self.controls.push_back(frame(ACK, seq, &[]))
            }
            ACK if payload.is_empty() && self.flight.as_ref().is_some_and(|f| f.0 == seq) => {
                self.flight = None;
                self.next = self.next.wrapping_add(1);
            }
            _ => {}
        }
    }

    fn send(&mut self, bytes: &[u8], now: Instant) {
        debug_assert!(self.flight.is_none() && !bytes.is_empty() && bytes.len() <= MAX);
        self.flight = Some((self.next, frame(DATA, self.next, bytes), now));
    }

    fn poll_transmit(&mut self, now: Instant) -> Option<Vec<u8>> {
        if let Some(control) = self.controls.pop_front() {
            return Some(control);
        }
        if !self.connected && !self.guest && now >= self.reset_at {
            self.reset_at = now + self.retransmit;
            return Some(frame(RESET, self.session.unwrap(), &[]));
        }
        if let Some((_, data, at)) = &mut self.flight
            && now >= *at
        {
            *at = now + self.retransmit;
            return Some(data.clone());
        }
        None
    }

    fn next_timeout(&self) -> Option<Instant> {
        if !self.connected && !self.guest {
            Some(self.reset_at)
        } else {
            self.flight.as_ref().map(|f| f.2)
        }
    }

    fn take_delivered(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.delivered)
    }
}

pub struct Accept;

pub struct Sessions {
    receiver: mpsc::UnboundedReceiver<DuplexStream>,
}
impl Sessions {
    pub async fn next(&mut self) -> Option<DuplexStream> {
        self.receiver.recv().await
    }
}

static SESSION: AtomicU32 = AtomicU32::new(0);

pub async fn connect<D>(device: D, config: Config) -> io::Result<DuplexStream>
where
    D: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u32;
    let id = time ^ SESSION.fetch_add(1, Ordering::Relaxed);
    let (app, pump_app) = tokio::io::duplex(4096);
    let (tx, rx) = oneshot::channel();
    let task = tokio::spawn(pump(
        device,
        config,
        Core::new(false, Some(id), config.retransmit),
        Some(pump_app),
        None,
        Some(tx),
    ));
    match tokio::time::timeout(config.connect_timeout, rx).await {
        Ok(Ok(())) => Ok(app),
        Ok(Err(_)) => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "link device closed",
        )),
        Err(_) => {
            task.abort();
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "link handshake timed out",
            ))
        }
    }
}

pub fn listen<D>(device: D, config: Config) -> Sessions
where
    D: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (tx, receiver) = mpsc::unbounded_channel();
    tokio::spawn(pump(
        device,
        config,
        Core::new(true, None, config.retransmit),
        None,
        Some(tx),
        None,
    ));
    Sessions { receiver }
}

async fn pump<D>(
    device: D,
    _config: Config,
    mut core: Core,
    mut app: Option<DuplexStream>,
    sessions: Option<mpsc::UnboundedSender<DuplexStream>>,
    mut ready: Option<oneshot::Sender<()>>,
) where
    D: AsyncRead + AsyncWrite + Unpin,
{
    let (mut reader, mut writer) = tokio::io::split(device);
    let mut input = [0; 4096];
    let mut app_input = [0; MAX];
    let mut output: VecDeque<u8> = VecDeque::new();
    let mut wire = Vec::new();
    let mut wire_pos = 0;
    let (mut app_read, mut app_write) = match app.take() {
        Some(stream) => {
            let (read, write) = tokio::io::split(stream);
            (Some(read), Some(write))
        }
        None => (None, None),
    };
    let mut closing = false;
    loop {
        if core.new_session {
            core.new_session = false;
            output.clear();
            wire.clear();
            wire_pos = 0;
            closing = false;
            let (external, internal) = tokio::io::duplex(4096);
            let (read, write) = tokio::io::split(internal);
            app_read = Some(read);
            app_write = Some(write);
            if sessions.as_ref().is_none_or(|s| s.send(external).is_err()) {
                return;
            }
        }
        if core.connected
            && let Some(tx) = ready.take()
            && tx.send(()).is_err()
        {
            return;
        }
        output.extend(core.take_delivered());
        if wire_pos == wire.len() {
            wire = core.poll_transmit(Instant::now()).unwrap_or_default();
            wire_pos = 0;
        }
        if closing
            && core.flight.is_none()
            && wire.is_empty()
            && core.controls.is_empty()
            && output.is_empty()
        {
            return;
        }
        let deadline = core
            .next_timeout()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(86400));
        tokio::select! {
            result = reader.read(&mut input) => match result {
                Ok(0) | Err(_) => return,
                Ok(n) => core.push_input(&input[..n]),
            },
            result = writer.write(&wire[wire_pos..]), if wire_pos < wire.len() => match result {
                Ok(0) | Err(_) => return,
                Ok(n) => wire_pos += n,
            },
            result = async { app_read.as_mut().unwrap().read(&mut app_input).await }, if app_read.is_some() && core.connected && core.flight.is_none() && !closing => match result {
                Ok(0) | Err(_) => closing = true,
                Ok(n) => core.send(&app_input[..n], Instant::now()),
            },
            result = async { app_write.as_mut().unwrap().write(output.make_contiguous()).await }, if app_write.is_some() && !output.is_empty() => match result {
                Ok(0) | Err(_) => { output.clear(); closing = true; },
                Ok(n) => { output.drain(..n); },
            },
            _ = tokio::time::sleep_until(deadline.into()) => {},
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/link.rs"]
mod tests;
