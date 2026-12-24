use std::fs;
use std::io::{self, Write};
use std::net::Ipv4Addr;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
#[cfg(windows)]
use std::os::windows::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use nestlet_runtime::{
    Backend, BootKind, Capabilities, DiskFormat, DiskStore, ImageError, Machine, MachineSpec,
    Platform, UserNetwork,
};
use nestlet_vmm::sys::LocalStream;

#[derive(Clone, Copy, Debug)]
pub enum Behavior {
    Ready,
    ExitBeforeReady,
    InvalidReady,
    NeverReady,
    IgnoreTerminate,
}

#[derive(Debug)]
pub struct ScriptedBackend {
    behavior: Behavior,
    pub launches: AtomicUsize,
    pub overlays: AtomicUsize,
    pub directories: Mutex<Vec<PathBuf>>,
    release: Arc<AtomicBool>,
}

impl ScriptedBackend {
    pub fn ready() -> Self {
        Self::new(Behavior::Ready)
    }
    pub fn new(behavior: Behavior) -> Self {
        Self {
            behavior,
            launches: AtomicUsize::new(0),
            overlays: AtomicUsize::new(0),
            directories: Mutex::new(Vec::new()),
            release: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn release(&self) {
        self.release.store(true, Ordering::SeqCst);
    }
}

impl Backend for ScriptedBackend {
    fn name(&self) -> &str {
        "scripted"
    }
    fn capabilities(&self) -> Capabilities<'_> {
        Capabilities {
            platforms: &[Platform::LINUX_AARCH64],
            boots: &[BootKind::Direct],
            console: Some("hvc0"),
            bridge_network: false,
            user_network: Some(UserNetwork {
                dns: Ipv4Addr::new(192, 0, 2, 53),
                host_forwards: false,
            }),
        }
    }
    fn disks(&self) -> &dyn DiskStore {
        self
    }
    fn launch(
        &self,
        _: &MachineSpec<'_>,
        socket: &Path,
        _: std::time::Duration,
    ) -> io::Result<Box<dyn Machine>> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        self.directories
            .lock()
            .unwrap()
            .push(socket.parent().unwrap().to_owned());
        let stopped = Arc::new(AtomicBool::new(matches!(
            self.behavior,
            Behavior::ExitBeforeReady
        )));
        let flag = stopped.clone();
        let behavior = self.behavior;
        let socket = socket.to_owned();
        let worker = thread::spawn(move || {
            if matches!(behavior, Behavior::ExitBeforeReady) {
                return;
            }
            let Ok(mut stream) = LocalStream::connect(&socket) else {
                flag.store(true, Ordering::SeqCst);
                return;
            };
            let message: &[u8] = match behavior {
                Behavior::Ready | Behavior::IgnoreTerminate => b"NESTLET_READY_V1\n",
                Behavior::InvalidReady => b"INVALID\n",
                Behavior::NeverReady => b"",
                Behavior::ExitBeforeReady => unreachable!(),
            };
            if stream.write_all(message).is_err() {
                flag.store(true, Ordering::SeqCst);
                return;
            }
            while !flag.load(Ordering::SeqCst) {
                thread::park_timeout(Duration::from_millis(5));
            }
        });
        Ok(Box::new(ScriptedMachine {
            stopped,
            release: self.release.clone(),
            ignore: matches!(self.behavior, Behavior::IgnoreTerminate),
            worker: Some(worker),
        }))
    }
}

impl DiskStore for ScriptedBackend {
    fn overlay_format(&self) -> DiskFormat {
        DiskFormat::Raw
    }
    fn create_overlay(&self, base: &Path, overlay: PathBuf, _: Duration) -> Result<(), ImageError> {
        self.overlays.fetch_add(1, Ordering::SeqCst);
        fs::copy(base, &overlay)
            .map(|_| ())
            .map_err(|source| ImageError {
                stage: "create overlay",
                path: overlay,
                source,
                child: None,
                cleanup: None,
            })
    }
    fn convert_overlay(
        &self,
        overlay: &Path,
        output: PathBuf,
        _: Duration,
    ) -> Result<(), ImageError> {
        fs::copy(overlay, &output)
            .map(|_| ())
            .map_err(|source| ImageError {
                stage: "convert overlay",
                path: output,
                source,
                child: None,
                cleanup: None,
            })
    }
}

#[derive(Debug)]
struct ScriptedMachine {
    stopped: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
    ignore: bool,
    worker: Option<JoinHandle<()>>,
}
impl Machine for ScriptedMachine {
    fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            self.worker.take().unwrap().join().unwrap();
        }
        Ok(self.worker.is_none().then(|| ExitStatus::from_raw(0)))
    }
    fn terminate(&mut self) -> io::Result<()> {
        if !self.ignore || self.release.load(Ordering::SeqCst) {
            self.stopped.store(true, Ordering::SeqCst);
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
        Ok(())
    }
    fn diagnostics(&self, _: bool) -> String {
        String::new()
    }
    fn guest_network_failed(&self) -> bool {
        false
    }
}
impl Drop for ScriptedMachine {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            worker.join().unwrap();
        }
    }
}
