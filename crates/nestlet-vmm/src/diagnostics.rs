use crate::sys::OutputReader;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

const LIMIT: usize = 8192;
const NETWORK_FAILURE: &[u8] = b"NESTLET_NETWORK_SETUP_FAILED!";

#[derive(Debug)]
pub(crate) struct Diagnostics {
    output: Arc<Mutex<Vec<u8>>>,
    network_failed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
}

impl Diagnostics {
    pub(crate) fn start(stream: OutputReader) -> io::Result<Self> {
        Self::collect(stream, LIMIT)
    }

    /// Only watch a boot console for the guest's report that its network failed.
    pub(crate) fn start_network(stream: OutputReader) -> io::Result<Self> {
        Self::collect(stream, 0)
    }

    fn collect(mut stream: OutputReader, limit: usize) -> io::Result<Self> {
        let output = Arc::new(Mutex::new(Vec::new()));
        let network_failed = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, done) = mpsc::channel();
        let worker_output = Arc::clone(&output);
        let worker_failed = Arc::clone(&network_failed);
        let worker_stop = Arc::clone(&stop);
        thread::Builder::new()
            .name("nestlet-vmm-stderr".into())
            .spawn(move || {
                let mut buffer = [0; 4096];
                let mut window = [0; NETWORK_FAILURE.len()];
                let mut next = 0;
                while !worker_stop.load(Ordering::Relaxed) {
                    match stream.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(count) => {
                            for &byte in &buffer[..count] {
                                window[next] = byte;
                                next = (next + 1) % window.len();
                                if byte == b'!'
                                    && window[next..]
                                        .iter()
                                        .chain(&window[..next])
                                        .eq(NETWORK_FAILURE.iter())
                                {
                                    worker_failed.store(true, Ordering::Relaxed);
                                }
                            }
                            let mut output = worker_output.lock().unwrap();
                            let keep = count.min(limit - output.len());
                            output.extend_from_slice(&buffer[..keep]);
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(_) => break,
                    }
                }
                let _ = sender.send(());
            })?;
        Ok(Self {
            output,
            network_failed,
            stop,
            done,
        })
    }

    /// Whether the guest reported on its boot console that it could not set up its network.
    pub(crate) fn network_failed(&self) -> bool {
        self.network_failed.load(Ordering::Relaxed)
    }

    pub(crate) fn text(&self, exited: bool) -> String {
        if exited {
            let _ = self.done.recv_timeout(Duration::from_millis(100));
        }
        String::from_utf8_lossy(&self.output.lock().unwrap())
            .trim()
            .to_owned()
    }
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
