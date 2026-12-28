use super::*;
use crate::Actor;
use nestlet_protocol::v3::{ConfigureLanRequest, LanObservation, lan_observation::State as Guest};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use tonic::Code;

#[cfg(target_os = "linux")]
use nestlet_vmm::tap::Tap;
/// No other host has bridges.
#[cfg(not(target_os = "linux"))]
use std::convert::Infallible as Tap;

/// The user the tests call as: the one running them, like a call made inside the host.
fn me() -> Caller {
    Caller(nestlet_vmm::sys::user_id())
}

/// Stand-in TAP devices: the peer end of a socket pair reads end of file once the machine
/// has dropped its end, as a real TAP disappears with its last descriptor.
#[cfg(target_os = "linux")]
static PEERS: Mutex<BTreeMap<String, std::os::unix::net::UnixStream>> = Mutex::new(BTreeMap::new());
#[cfg(target_os = "linux")]
static NEXT_TAP: AtomicUsize = AtomicUsize::new(0);

#[cfg(target_os = "linux")]
fn fake_tap(_: &str) -> io::Result<Tap> {
    let (ours, peer) = std::os::unix::net::UnixStream::pair()?;
    peer.set_nonblocking(true)?;
    let name = format!("nstfake{:04}", NEXT_TAP.fetch_add(1, Ordering::SeqCst));
    PEERS.lock().unwrap().insert(name.clone(), peer);
    Ok(Tap::from_parts(name, ours.into()))
}

#[cfg(target_os = "linux")]
fn refusing_tap(_: &str) -> io::Result<Tap> {
    Err(nestlet_vmm::tap::attach_error(
        io::ErrorKind::PermissionDenied,
        "open /dev/net/tun: permission denied",
    ))
}

#[cfg(target_os = "linux")]
fn tap_is_open(name: &str) -> bool {
    use std::io::Read;
    let peers = PEERS.lock().unwrap();
    !matches!((&peers[name]).read(&mut [0u8; 1]), Ok(0))
}

/// Whether the TAP is closed. A process another test spawns at the same moment holds a copy of
/// every descriptor until it execs, so a close can show up a few milliseconds late.
#[cfg(target_os = "linux")]
fn tap_closed(name: &str) -> bool {
    for _ in 0..200 {
        if !tap_is_open(name) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

/// What the fake guest says about its NIC: `current` is the truth the guest reports, and
/// every configuration request it received is kept.
struct FakeLan {
    requests: Mutex<Vec<ConfigureLanRequest>>,
    observations: AtomicUsize,
    current: Mutex<LanObservation>,
    /// The guest cannot be reached.
    unreachable: AtomicBool,
    /// The guest agent predates LAN networking.
    old_agent: AtomicBool,
}

fn guest_says(state: Guest, address: &str, detail: &str) -> LanObservation {
    LanObservation {
        state: state as i32,
        address: address.into(),
        prefix: if address.is_empty() { 0 } else { 24 },
        gateway: if address.is_empty() {
            ""
        } else {
            "192.168.77.1"
        }
        .into(),
        dns: if address.is_empty() {
            vec![]
        } else {
            vec!["192.168.77.1".into()]
        },
        detail: detail.into(),
        mac: String::new(),
    }
}

impl Default for FakeLan {
    fn default() -> Self {
        Self {
            requests: Mutex::default(),
            observations: AtomicUsize::new(0),
            current: Mutex::new(guest_says(Guest::Configured, "192.168.77.20", "")),
            unreachable: AtomicBool::new(false),
            old_agent: AtomicBool::new(false),
        }
    }
}

impl FakeLan {
    fn say(&self, state: Guest, address: &str, detail: &str) {
        *self.current.lock().unwrap() = guest_says(state, address, detail);
    }
}

impl network::Lan for FakeLan {
    fn configure(&self, request: ConfigureLanRequest, _: Duration) -> io::Result<LanObservation> {
        self.requests.lock().unwrap().push(request);
        self.observe("", Duration::ZERO)
    }

    fn observe(&self, _: &str, _: Duration) -> io::Result<LanObservation> {
        self.observations.fetch_add(1, Ordering::SeqCst);
        if self.unreachable.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the guest did not answer",
            ));
        }
        Ok(self.current.lock().unwrap().clone())
    }
}

#[derive(Default)]
struct Probe {
    lan: Arc<FakeLan>,
    /// The network of each `boot`, and the TAPs it created.
    networks: Mutex<Vec<Option<NetworkConfig>>>,
    #[cfg(target_os = "linux")]
    taps: Mutex<Vec<String>>,
    boots: AtomicUsize,
    live: AtomicUsize,
    /// `Some(retain)` makes the next boot fail, keeping the machine when `retain`.
    boot_failure: Mutex<Option<bool>>,
    stop_fails: AtomicBool,
    /// Every running instance has exited on its own.
    exited: AtomicBool,
    seal_fails: AtomicBool,
    /// With `seal_fails`, the guest powered off before the seal failed.
    seal_powered_off: AtomicBool,
    /// A seal waits here, flagging `seal_entered`, until this is cleared.
    seal_hold: AtomicBool,
    seal_entered: AtomicBool,
    parents: Mutex<Vec<String>>,
    /// The volume mounts of each boot as (image file name, guest path).
    mounts: Mutex<Vec<Vec<(String, String)>>>,
    /// The directories each boot, image boot, view boot and restore was asked to serve, with the
    /// kind of boot.
    directories: Mutex<Vec<(&'static str, Vec<DirectoryMount>)>>,
    /// Directory mounts are unavailable on this host.
    no_directories: AtomicBool,
    /// The host runs machines from images and nothing else.
    limited: AtomicBool,
    /// Copying a directory fails.
    copy_directory_fails: AtomicBool,
    /// Guest commands run so far, joined by spaces.
    commands: Mutex<Vec<String>>,
    /// Guest commands containing this text exit with code 1.
    failing: Mutex<Option<&'static str>>,
    /// Commands stopped because their caller went away.
    cancelled: AtomicUsize,
    /// The build command never ends by itself.
    hang_builds: AtomicBool,
    /// Disk copies for a commit, and whether the next ones fail.
    copies: AtomicUsize,
    copy_fails: AtomicBool,
    /// What the fake commit command writes to its output volume, and where that volume is.
    layer: Mutex<Option<Vec<u8>>>,
    out_image: Mutex<Option<PathBuf>>,
    /// The guest's files by absolute path.
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    no_capture: AtomicBool,
    captures: AtomicUsize,
    view_boots: AtomicUsize,
    /// `Some((n, retain))` makes the n-th boot from a view (from 0) fail.
    view_boot_failure: Mutex<Option<(usize, bool)>>,
    /// Bridges and sizes the views were booted with.
    view_boot_args: Mutex<Vec<(MachineResources, bool)>>,
    image_boots: Mutex<Vec<(PathBuf, MachineResources)>>,
    /// Sizes the disk machines were booted with.
    boot_shapes: Mutex<Vec<MachineResources>>,
    no_memory: AtomicBool,
    checkpoint_fails: AtomicBool,
    checkpoints: AtomicUsize,
    /// What the host reports as snapshot compatibility.
    facts: Mutex<Vec<(String, String)>>,
    restores: AtomicUsize,
    /// `Some(retain)` makes the next restore fail, keeping the machine when `retain`.
    restore_failure: Mutex<Option<bool>>,
    /// Sizes the restores were booted with.
    restore_args: Mutex<Vec<MachineResources>>,
    restarts: AtomicUsize,
    /// Restarts fail while this is set, leaving the retained disks.
    restart_fails: AtomicBool,
    unrestartable: AtomicBool,
    /// Seconds the guest clock reads ahead of the host after being set.
    clock_skew: AtomicI64,
    /// The guest's side of the foreground processes not yet taken by a test.
    guest_processes: Mutex<Vec<GuestProcess>>,
    /// The guest end of every foreground process ever opened.
    process_streams: Mutex<
        Vec<tokio::sync::mpsc::WeakSender<Result<nestlet_protocol::v3::ProcessEvent, Status>>>,
    >,
    /// The guest refuses foreground processes.
    processes_refused: AtomicBool,
    /// The guest runs processes in an image's root, as an image machine's does.
    image_processes: AtomicBool,
    /// Ids the host asked the guest to stop, and how it answers: held until cleared, then
    /// confirmed unless `stop_unconfirmed`.
    process_stops: Mutex<Vec<u64>>,
    stop_hold: AtomicBool,
    stop_unconfirmed: AtomicBool,
    /// Graceful power offs of the guest.
    shutdowns: AtomicUsize,
    /// Foreground processes whose guest stream was still open as a guest was shut down or stopped.
    open_at_shutdown: AtomicUsize,
}

/// What the host sent a foreground process and where the fake guest answers it.
struct GuestProcess {
    input: tokio::sync::mpsc::Receiver<nestlet_protocol::v3::RunInput>,
    events: tokio::sync::mpsc::Sender<Result<nestlet_protocol::v3::ProcessEvent, Status>>,
}

struct FakeProcesses(Arc<Probe>);

#[tonic::async_trait]
impl ProcessHost for FakeProcesses {
    fn guest_root(&self) -> bool {
        !self.0.image_processes.load(Ordering::SeqCst)
    }

    async fn run(
        &self,
        input: tokio::sync::mpsc::Receiver<nestlet_protocol::v3::RunInput>,
        _guest_statistics: bool,
    ) -> Result<process::Events, Box<Status>> {
        if self.0.processes_refused.load(Ordering::SeqCst) {
            return Err(Status::failed_precondition("no foreground").into());
        }
        let (events, receiver) = tokio::sync::mpsc::channel(8);
        self.0
            .process_streams
            .lock()
            .unwrap()
            .push(events.downgrade());
        self.0
            .guest_processes
            .lock()
            .unwrap()
            .push(GuestProcess { input, events });
        Ok(Box::pin(tokio_stream::wrappers::ReceiverStream::new(
            receiver,
        )))
    }

    async fn stop(&self, id: u64) -> bool {
        self.0.process_stops.lock().unwrap().push(id);
        while self.0.stop_hold.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        !self.0.stop_unconfirmed.load(Ordering::SeqCst)
    }
}

struct FakeRuntime(Arc<Probe>, PathBuf);

/// `layer` is what a capture links; `last` is the newest view of its chain.
struct FakeInstance {
    probe: Arc<Probe>,
    layer: PathBuf,
    root: PathBuf,
    last: Option<Arc<FrozenDisk>>,
    /// Released when the machine is dropped.
    _tap: Option<Tap>,
}

impl FakeInstance {
    fn boxed(
        runtime: &FakeRuntime,
        layer: &Path,
        last: Option<Arc<FrozenDisk>>,
    ) -> Box<dyn Instance> {
        Self::tapped(runtime, layer, last, None)
    }

    fn tapped(
        runtime: &FakeRuntime,
        layer: &Path,
        last: Option<Arc<FrozenDisk>>,
        tap: Option<Tap>,
    ) -> Box<dyn Instance> {
        runtime.0.live.fetch_add(1, Ordering::SeqCst);
        Box::new(Self {
            probe: runtime.0.clone(),
            layer: layer.to_owned(),
            root: runtime.1.clone(),
            last,
            _tap: tap,
        })
    }
}

impl Drop for FakeInstance {
    fn drop(&mut self) {
        self.probe.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Runtime for FakeRuntime {
    fn kill_processes(&self) -> io::Result<()> {
        Ok(())
    }

    fn use_scratch(&mut self, dir: &Path) {
        self.1 = dir.to_owned();
    }

    fn limited(&self) -> Option<&'static str> {
        self.0.limited.load(Ordering::SeqCst).then_some("macOS")
    }

    fn directories(&self) -> io::Result<()> {
        if self.0.no_directories.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "directory mounts are unavailable",
            ));
        }
        Ok(())
    }

    fn copy_directory(&self, _: u32, source: &Path, destination: &Path) -> io::Result<()> {
        fn tree(from: &Path, to: &Path) -> io::Result<()> {
            for entry in fs::read_dir(from)? {
                let entry = entry?;
                let target = to.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    fs::create_dir(&target)?;
                    tree(&entry.path(), &target)?;
                } else {
                    fs::copy(entry.path(), target)?;
                }
            }
            Ok(())
        }
        if self.0.copy_directory_fails.load(Ordering::SeqCst) {
            return Err(io::Error::other("no space left"));
        }
        tree(source, destination)
    }

    fn boot_system(
        &self,
        disk: &Path,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        volumes: &[VolumeMount],
        directories: &[DirectoryMount],
        _: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.0.boots.fetch_add(1, Ordering::SeqCst);
        self.0
            .directories
            .lock()
            .unwrap()
            .push(("boot", directories.to_vec()));
        self.0.boot_shapes.lock().unwrap().push(resources);
        // The VM creates its TAP when it launches, before it can fail for any other reason.
        #[cfg(not(target_os = "linux"))]
        let tap = None;
        #[cfg(target_os = "linux")]
        let tap = match network.as_ref().and_then(|network| network.bridge.as_ref()) {
            Some(bridge) => match (bridge.tap_source)(&bridge.bridge) {
                Ok(tap) => {
                    self.0.taps.lock().unwrap().push(tap.name().to_owned());
                    Some(tap)
                }
                Err(error) => {
                    return Err(BootFailure {
                        message: format!("launch QEMU: {error}"),
                        retained: None,
                        network_unavailable: nestlet_vmm::tap::is_attach_error(&error),
                    });
                }
            },
            None => None,
        };
        self.0.networks.lock().unwrap().push(network);
        *self.0.out_image.lock().unwrap() = volumes
            .iter()
            .find(|v| v.guest_path == "/out")
            .map(|v| v.image.clone());
        self.0.mounts.lock().unwrap().push(
            volumes
                .iter()
                .map(|v| {
                    let image = v.image.file_name().unwrap().to_string_lossy().into_owned();
                    (image, v.guest_path.clone())
                })
                .collect(),
        );
        let failure = self.0.boot_failure.lock().unwrap().take();
        match failure {
            None => Ok(FakeInstance::tapped(self, disk, None, tap)),
            Some(retain) => Err(BootFailure {
                message: "boot failed".into(),
                retained: retain.then(|| FakeInstance::tapped(self, disk, None, tap)),
                network_unavailable: false,
            }),
        }
    }

    fn boot_image(
        &self,
        source: ImageSource<'_>,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        _: Option<&Path>,
        _: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        let (ImageSource::Layout(source) | ImageSource::Disk(source)) = source;
        self.0.boots.fetch_add(1, Ordering::SeqCst);
        self.0
            .directories
            .lock()
            .unwrap()
            .push(("image", directories.to_vec()));
        self.0.networks.lock().unwrap().push(network);
        self.0
            .image_boots
            .lock()
            .unwrap()
            .push((source.to_owned(), resources));
        Ok(FakeInstance::boxed(self, source, None))
    }

    fn flatten(&self, view: &Path, to: &Path, _: Duration) -> io::Result<()> {
        fs::copy(view, to).map(|_| ())
    }

    fn settle_image_disk(&self, dir: &Path, _: Duration) -> io::Result<()> {
        assert!(dir.join("base.qcow2").is_file());
        Ok(())
    }

    fn flatten_for_commit(
        &self,
        _: &Path,
        overlay: &Path,
        base: &Path,
        top: &Path,
    ) -> io::Result<()> {
        fs::write(base, b"base")?;
        fs::copy(overlay, top).map(|_| ())
    }

    fn live_disk_capture(&self) -> bool {
        !self.0.no_capture.load(Ordering::SeqCst)
    }

    fn memory_checkpoint(&self) -> bool {
        !self.0.no_memory.load(Ordering::SeqCst)
    }

    fn compatibility(&self) -> io::Result<Vec<(String, String)>> {
        Ok(self.0.facts.lock().unwrap().clone())
    }

    fn restore(
        &self,
        view: Arc<FrozenDisk>,
        image: MemoryImage,
        resources: MachineResources,
        directories: &[DirectoryMount],
        _: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.0.boots.fetch_add(1, Ordering::SeqCst);
        self.0
            .directories
            .lock()
            .unwrap()
            .push(("restore", directories.to_vec()));
        self.0.restores.fetch_add(1, Ordering::SeqCst);
        self.0.restore_args.lock().unwrap().push(resources);
        let path = view.path().to_owned();
        let failure = self.0.restore_failure.lock().unwrap().take();
        // The files must still be there when the machine boots.
        let present = image.memory.is_file() && image.vars.is_file();
        match failure {
            None if present => Ok(FakeInstance::boxed(self, &path, Some(view))),
            None => Err(BootFailure {
                message: "memory image is missing".into(),
                retained: None,
                network_unavailable: false,
            }),
            Some(retain) => Err(BootFailure {
                message: "restore failed".into(),
                retained: retain.then(|| FakeInstance::boxed(self, &path, Some(view))),
                network_unavailable: false,
            }),
        }
    }

    fn boot_view(
        &self,
        view: Arc<FrozenDisk>,
        resources: MachineResources,
        network: Option<NetworkConfig>,
        directories: &[DirectoryMount],
        _: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.0.boots.fetch_add(1, Ordering::SeqCst);
        self.0
            .directories
            .lock()
            .unwrap()
            .push(("view", directories.to_vec()));
        self.0
            .view_boot_args
            .lock()
            .unwrap()
            .push((resources, network.is_some()));
        let nth = self.0.view_boots.fetch_add(1, Ordering::SeqCst);
        let failure = {
            let mut planned = self.0.view_boot_failure.lock().unwrap();
            match *planned {
                Some((at, retain)) if at == nth => planned.take().map(|_| retain),
                _ => None,
            }
        };
        let path = view.path().to_owned();
        match failure {
            None => Ok(FakeInstance::boxed(self, &path, Some(view))),
            Some(retain) => Err(BootFailure {
                message: "boot failed".into(),
                retained: retain.then(|| FakeInstance::boxed(self, &path, Some(view))),
                network_unavailable: false,
            }),
        }
    }
}

impl FakeInstance {
    /// Counts the processes this host still relays as the guest goes away.
    fn note_open_processes(&self) {
        let open = self
            .probe
            .process_streams
            .lock()
            .unwrap()
            .iter()
            .filter(|events| events.upgrade().is_some_and(|events| !events.is_closed()))
            .count();
        self.probe
            .open_at_shutdown
            .fetch_add(open, Ordering::SeqCst);
    }
}

impl Instance for FakeInstance {
    fn processes(&self) -> io::Result<Arc<dyn ProcessHost>> {
        Ok(Arc::new(FakeProcesses(self.probe.clone())))
    }

    fn lan(&self) -> io::Result<Arc<dyn network::Lan>> {
        if self.probe.lan.old_agent.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the guest agent has no LAN networking; rebuild the system disk with a current agent",
            ));
        }
        Ok(self.probe.lan.clone())
    }

    fn read_file(&self, path: &str, max: u64) -> io::Result<Vec<u8>> {
        let files = self.probe.files.lock().unwrap();
        let data = files
            .get(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))?;
        if data.len() as u64 > max {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, "too large"));
        }
        Ok(data.clone())
    }

    fn write_file(&self, path: &str, _: u32, data: Vec<u8>) -> io::Result<u64> {
        let size = data.len() as u64;
        self.probe.files.lock().unwrap().insert(path.into(), data);
        Ok(size)
    }

    fn exec(
        &self,
        argv: Vec<String>,
        _: Duration,
        max_output: usize,
        cancel: &AtomicBool,
    ) -> io::Result<Execution> {
        let mut stdout = Capture::new(max_output);
        let line = argv.join(" ");
        let commit = line.ends_with("nestlet-commit");
        let build = line.ends_with("nestlet-build") || commit;
        if line == "hang"
            || (line.ends_with("nestlet-build") && self.probe.hang_builds.load(Ordering::SeqCst))
        {
            let until = Instant::now() + Duration::from_secs(10);
            while !cancel.load(Ordering::SeqCst) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            if cancel.load(Ordering::SeqCst) {
                self.probe.cancelled.fetch_add(1, Ordering::SeqCst);
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "caller went away",
                ));
            }
        }
        let clock = line == "date +%s";
        match clock {
            true => {
                let skew = self.probe.clock_skew.load(Ordering::SeqCst);
                stdout.push((host_seconds() + skew).to_string().as_bytes());
            }
            false => stdout.push(line.as_bytes()),
        }
        self.probe.commands.lock().unwrap().push(line.clone());
        let failing = *self.probe.failing.lock().unwrap();
        let code = match line {
            _ if failing.is_some_and(|text| line.contains(text)) => 1,
            _ if build => 0,
            _ if line == "sync" || line.contains("machine-id") => 0,
            _ if clock || line.starts_with("date -u -s @") => 0,
            _ => argv.len() as i32,
        };
        if commit && code == 0 {
            let layer = self.probe.layer.lock().unwrap().clone();
            let image = self.probe.out_image.lock().unwrap().clone();
            if let (Some(layer), Some(image)) = (layer, image) {
                let staged = image.with_extension("layer");
                fs::write(&staged, layer)?;
                let status = std::process::Command::new("debugfs")
                    .args(["-w", "-R"])
                    .arg(format!("write {} layer.tar", staged.display()))
                    .arg(&image)
                    .output()?
                    .status;
                assert!(status.success());
                fs::remove_file(staged)?;
            }
        }
        let mut stderr = Capture::new(max_output);
        if build && code == 1 {
            stderr.push(b"failed step: [2/3] RUN false (exit status 1)\n#4 ERROR: exit code: 1\n");
        }
        Ok(Execution {
            status: ExitStatus::Code(code),
            stdout,
            stderr,
        })
    }

    fn copy_image_disk(&mut self, to: &Path, _: Duration) -> io::Result<()> {
        if self.probe.copy_fails.load(Ordering::SeqCst) {
            return Err(io::Error::other("the disk did not copy"));
        }
        self.probe.copies.fetch_add(1, Ordering::SeqCst);
        fs::write(to, b"overlay")
    }

    fn export_image_disk(&mut self, dir: &Path, timeout: Duration) -> io::Result<()> {
        fs::write(dir.join("base.qcow2"), b"base")?;
        self.copy_image_disk(&dir.join("disk.qcow2"), timeout)
    }

    fn shutdown(&mut self, _: Duration) -> io::Result<()> {
        self.probe.shutdowns.fetch_add(1, Ordering::SeqCst);
        self.note_open_processes();
        Ok(())
    }

    fn seal(
        &mut self,
        store: &SystemDiskStore,
        id: &str,
        parent: &str,
        _: Duration,
    ) -> io::Result<DiskManifest> {
        self.note_open_processes();
        self.probe.parents.lock().unwrap().push(parent.to_owned());
        self.probe.seal_entered.store(true, Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(10);
        while self.probe.seal_hold.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.probe.seal_fails.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no power off"));
        }
        // The real seal publishes the overlay; the fake publishes a stand-in generation.
        store.import_base(id, "node", &self.layer)
    }

    fn capture(&mut self, _: Duration) -> io::Result<Arc<FrozenDisk>> {
        self.probe.captures.fetch_add(1, Ordering::SeqCst);
        self.freeze_stopped()
    }

    fn checkpoint(&mut self, directory: &Path, timeout: Duration) -> io::Result<Checkpoint> {
        self.probe.checkpoints.fetch_add(1, Ordering::SeqCst);
        fs::create_dir(directory)?;
        let memory = directory.join("memory.img");
        let vars = directory.join("vars.fd");
        fs::write(&memory, b"ram")?;
        fs::write(&vars, b"vars")?;
        let view = self.capture(timeout)?;
        if self.probe.checkpoint_fails.load(Ordering::SeqCst) {
            // The real checkpoint removes its directory, and the view goes with its handle.
            fs::remove_dir_all(directory)?;
            return Err(io::Error::other("the memory did not save"));
        }
        Ok(Checkpoint { view, memory, vars })
    }

    fn freeze_stopped(&mut self) -> io::Result<Arc<FrozenDisk>> {
        let view = FrozenDisk::link(&self.root, &self.layer, self.last.take())?;
        self.last = Some(view.clone());
        Ok(view)
    }

    fn stop(&mut self) -> io::Result<()> {
        self.note_open_processes();
        match self.probe.stop_fails.load(Ordering::SeqCst) {
            true => Err(io::Error::other("qemu did not exit")),
            false => Ok(()),
        }
    }

    fn running(&mut self) -> bool {
        self.probe.seal_fails.load(Ordering::SeqCst)
            && !self.probe.seal_powered_off.load(Ordering::SeqCst)
    }

    fn exited(&mut self) -> bool {
        self.probe.exited.load(Ordering::SeqCst)
    }

    fn restartable(&self) -> bool {
        !self.probe.unrestartable.load(Ordering::SeqCst)
    }

    fn restart(&mut self, _: Duration) -> io::Result<()> {
        if self.probe.restart_fails.load(Ordering::SeqCst) {
            return Err(io::Error::other("guest control did not come up"));
        }
        self.probe.restarts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires KVM; set NESTLET_TEST_ENGINE_DIR and NESTLET_TEST_SHARE_PROCESS"]
async fn volatile_service_starts_real_image_machine() {
    real_machine(false).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires KVM; set NESTLET_TEST_ENGINE_DIR, NESTLET_TEST_SHARE_PROCESS and NESTLET_TEST_SYSTEM_DISK"]
async fn volatile_service_snapshots_and_forks_real_system_machine() {
    real_machine(true).await;
}

#[cfg(target_os = "linux")]
async fn real_machine(checkpoint: bool) {
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let engine_dir = PathBuf::from(std::env::var_os("NESTLET_TEST_ENGINE_DIR").unwrap());
    let manifest = fs::read(engine_dir.join("MANIFEST.json")).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let engine = crate::VerifiedEngine::open(
        &engine_dir,
        value["version"].as_str().unwrap(),
        Sha256::digest(&manifest).into(),
        1 << 32,
    )
    .unwrap();
    let storage = Arc::new(crate::RuntimeStorage::scratch());
    let owner = storage.process_owner().unwrap();
    let (service, _) = crate::host_grpc::embedded_service(
        &storage,
        &engine,
        &owner,
        8,
        Duration::from_secs(30),
        u64::MAX,
        Vec::new(),
    )
    .unwrap();
    let executable = fs::read(std::env::var_os("NESTLET_TEST_SHARE_PROCESS").unwrap()).unwrap();
    let mut layer = tar::Builder::new(Vec::new());
    if checkpoint {
        let disk = PathBuf::from(std::env::var_os("NESTLET_TEST_SYSTEM_DISK").unwrap());
        service
            .inner()
            .unwrap()
            .store
            .import_base("testbase", "system", &disk)
            .unwrap();
    }
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o755);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_size(executable.len() as u64);
    header.set_cksum();
    layer
        .append_data(&mut header, "process", executable.as_slice())
        .unwrap();
    let layer = layer.into_inner().unwrap();
    let (archive, _) = crate::images::tests::archive(&[layer], crate::images::tests::CREATED);
    let archive_path = storage.logical_path(Path::new("image.tar")).unwrap();
    storage
        .open_file(Path::new("image.tar"), crate::StorageFileMode::CreateNew)
        .unwrap()
        .write_all(&archive)
        .unwrap();
    service
        .inner()
        .unwrap()
        .images
        .load(&archive_path, Some("app"), Actor::Unrestricted)
        .unwrap();
    let external = tempfile::tempdir().unwrap();
    let nested = external.path().join("nested");
    fs::create_dir(&nested).unwrap();
    struct Mounted(Option<std::ffi::CString>);
    impl Drop for Mounted {
        fn drop(&mut self) {
            if let Some(path) = &self.0 {
                unsafe { libc::umount2(path.as_ptr(), libc::MNT_DETACH) };
            }
        }
    }
    let _mount = if std::env::var_os("NESTLET_TEST_SUBMOUNT").is_some() {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(nested.as_os_str().as_bytes()).unwrap();
        assert_eq!(
            unsafe {
                libc::mount(
                    c"tmpfs".as_ptr(),
                    path.as_ptr(),
                    c"tmpfs".as_ptr(),
                    0,
                    c"size=1m,mode=755".as_ptr().cast(),
                )
            },
            0,
            "{}",
            io::Error::last_os_error()
        );
        Mounted(Some(path))
    } else {
        Mounted(None)
    };
    fs::write(nested.join("marker"), b"hello").unwrap();
    let external_volume = service
        .op_create_volume(
            me(),
            wire::CreateVolumeRequest {
                name: "external".into(),
                path: Some(external.path().to_str().unwrap().into()),
            },
        )
        .await
        .unwrap()
        .into_inner();
    let internal_volume = service
        .op_create_volume(
            me(),
            wire::CreateVolumeRequest {
                name: "internal".into(),
                path: None,
            },
        )
        .await
        .unwrap()
        .into_inner();
    let machine = service
        .op_create_machine(
            me(),
            wire::CreateMachineRequest {
                mounts: vec![
                    wire::Mount {
                        volume: external_volume.name,
                        volume_id: external_volume.id,
                        path: "/external".into(),
                        read_only: Some(true),
                        ..Default::default()
                    },
                    wire::Mount {
                        volume: internal_volume.name,
                        volume_id: internal_volume.id,
                        path: "/internal".into(),
                        read_only: Some(false),
                        ..Default::default()
                    },
                ],
                request_id: "real-image".into(),
                disk_id: if checkpoint {
                    "testbase".into()
                } else {
                    String::new()
                },
                image: (!checkpoint).then(|| wire::ImageRef {
                    host_id: String::new(),
                    reference: "app".into(),
                }),
                ..request()
            },
        )
        .await
        .unwrap()
        .into_inner();
    assert!(!machine.machine_id.is_empty());
    let result = service
        .op_exec_machine_command(
            me(),
            wire::ExecMachineCommandRequest {
                machine_id: machine.machine_id.clone(),
                argv: if checkpoint {
                    vec!["/bin/sh".into(), "-c".into(), "test \"$(cat /external/nested/marker)\" = hello && printf ok > /internal/result".into()]
                } else {
                    vec!["/process".into(), "share-probe".into()]
                },
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        result.outcome,
        Some(wire::exec_machine_command_response::Outcome::Code(0))
    );
    assert_eq!(
        fs::read(Path::new(&internal_volume.path).join("result")).unwrap(),
        b"ok"
    );
    if checkpoint {
        for (name, mode) in [
            ("shared", wire::VolumeCheckpointMode::Shared),
            ("copy", wire::VolumeCheckpointMode::Copy),
        ] {
            let snapshot = service
                .op_create_snapshot(
                    me(),
                    wire::CreateSnapshotRequest {
                        request_id: format!("snapshot-{name}"),
                        source: machine.machine_id.clone(),
                        name: name.into(),
                        timeout_ms: 0,
                        volume_mode: mode as i32,
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
                .into_inner();
            let restored = service
                .op_restore_snapshot(
                    me(),
                    wire::RestoreSnapshotRequest {
                        request_id: format!("restore-{name}"),
                        snapshot: snapshot.name,
                        snapshot_id: snapshot.id,
                        name: String::new(),
                        start_timeout_ms: 0,
                    },
                )
                .await
                .unwrap()
                .into_inner()
                .machine
                .unwrap();
            let fork = service
                .op_fork_machine(
                    me(),
                    wire::ForkMachineRequest {
                        request_id: format!("fork-{name}"),
                        source: machine.machine_id.clone(),
                        volume_mode: mode as i32,
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
                .into_inner();
            for derived in [restored, fork] {
                let result = service.op_exec_machine_command(me(), wire::ExecMachineCommandRequest {
                    machine_id: derived.machine_id.clone(),
                    argv: vec!["/bin/sh".into(), "-c".into(), "test \"$(cat /internal/result)\" = ok && test \"$(cat /external/nested/marker)\" = hello && printf child > /internal/result".into()],
                    ..Default::default()
                }).await.unwrap().into_inner();
                assert_eq!(
                    result.outcome,
                    Some(wire::exec_machine_command_response::Outcome::Code(0))
                );
                let source = Path::new(&internal_volume.path).join("result");
                let expected: &[u8] = if mode == wire::VolumeCheckpointMode::Shared {
                    b"child"
                } else {
                    b"ok"
                };
                assert_eq!(fs::read(&source).unwrap(), expected);
                fs::write(source, b"ok").unwrap();
                service
                    .op_delete_machine(
                        me(),
                        wire::DeleteMachineRequest {
                            machine_id: derived.machine_id,
                        },
                    )
                    .await
                    .unwrap();
            }
        }
    }
    if std::env::var_os("NESTLET_TEST_HOLD_OWNED").is_some() {
        println!("NESTLET_OWNED_READY");
        std::io::stdout().flush().unwrap();
        loop {
            std::thread::park();
        }
    }
    service.shutdown(&AtomicBool::new(false)).unwrap();
    drop(service);
    owner.kill().unwrap();
    owner.wait_all(Duration::from_secs(10)).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires a packaged engine and KVM; set NESTLET_TEST_ENGINE_DIR and NESTLET_TEST_SHARE_PROCESS"]
fn sigkill_reaps_real_vm_and_share_helpers() {
    use std::io::{BufRead, BufReader};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::process::{Command, Stdio};

    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let mut child = ChildGuard(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "host_grpc::machines::tests::volatile_service_starts_real_image_machine",
                "--nocapture",
            ])
            .env("NESTLET_TEST_HOLD_OWNED", "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let mut ready = false;
    for line in BufReader::new(stdout).lines() {
        let line = line.unwrap();
        if line.contains("NESTLET_OWNED_READY") {
            ready = true;
            break;
        }
    }
    assert!(ready, "child exited before the real machine was ready");
    let tasks = format!("/proc/{}/task", child.0.id());
    let mut owned = Vec::new();
    for task in fs::read_dir(tasks).unwrap() {
        let children = fs::read_to_string(task.unwrap().path().join("children")).unwrap();
        for pid in children.split_whitespace() {
            let pid: libc::pid_t = pid.parse().unwrap();
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) as i32 };
            assert!(fd >= 0, "pidfd_open: {}", io::Error::last_os_error());
            owned.push(unsafe { OwnedFd::from_raw_fd(fd) });
        }
    }
    assert!(owned.len() >= 3, "expected QEMU and two virtiofsd children");
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    for fd in owned {
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(
            unsafe { libc::poll(&mut poll, 1, 10_000) },
            1,
            "owned child survived SIGKILL"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn volatile_service_refuses_detached_machines_before_start() {
    let storage = Arc::new(crate::RuntimeStorage::scratch());
    let store = SystemDiskStore::open_volatile(&storage).unwrap();
    let probe = Arc::new(Probe::default());
    let runtime = FakeRuntime(probe.clone(), store.root().to_owned());
    let service = Service::new_volatile(
        Box::new(runtime),
        store,
        VolumeStore::open_volatile(&storage).unwrap(),
        ImageCatalog::open_embedded(&storage, crate::ImageLimits::default()).unwrap(),
        crate::disk_snapshots::SnapshotStore::open(&storage.logical_root(), storage.kept())
            .unwrap(),
        1,
        Duration::from_secs(30),
    )
    .unwrap();
    let error = service
        .op_create_machine(
            me(),
            wire::CreateMachineRequest {
                request_id: "detached".into(),
                ownership_mode: wire::OwnershipMode::Detached as i32,
                ..request()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    assert!(error.message().contains("detached"));
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: PathBuf,
    probe: Arc<Probe>,
    service: Service,
}

fn fixture(bridges: &[&str], max_machines: usize) -> Fixture {
    fixture_with_lease(bridges, max_machines, Duration::from_secs(3600))
}

fn fixture_with_lease(bridges: &[&str], max_machines: usize, lease: Duration) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.qcow2");
    // A qcow2 header without a backing file is all the store checks of a base.
    let mut header = vec![0u8; 104];
    header[..4].copy_from_slice(b"QFI\xfb");
    fs::write(&source, header).unwrap();
    let store = SystemDiskStore::open(&dir.path().join("store")).unwrap();
    store.import_base("base", "node", &source).unwrap();
    let root = store.root().to_owned();
    let probe = Arc::new(Probe::default());
    let runtime = FakeRuntime(probe.clone(), root.clone());
    *probe.facts.lock().unwrap() = facts(&[("cpu", "host"), ("qemu", "11.0")]);
    let service = Service::new(
        Box::new(runtime),
        SystemDiskStore::open(&root).unwrap(),
        VolumeStore::open(&root).unwrap(),
        ImageCatalog::open(&root, crate::ImageLimits::default()).unwrap(),
        bridges.iter().map(|b| (*b).to_owned()).collect(),
        max_machines,
        lease,
    )
    .unwrap();
    Fixture {
        _dir: dir,
        store: root,
        probe,
        service,
    }
}

impl Fixture {
    async fn start(&self, request_id: &str, name: &str) -> Result<wire::Machine, Status> {
        self.start_with(wire::CreateMachineRequest {
            request_id: request_id.into(),
            name: name.into(),
            ..request()
        })
        .await
    }

    async fn start_with(
        &self,
        request: wire::CreateMachineRequest,
    ) -> Result<wire::Machine, Status> {
        self.service
            .op_create_machine(me(), request)
            .await
            .map(Response::into_inner)
    }

    async fn fork(
        &self,
        request_id: &str,
        source: &str,
        name: &str,
    ) -> Result<wire::Machine, Status> {
        self.fork_with(wire::ForkMachineRequest {
            request_id: request_id.into(),
            source: source.into(),
            name: name.into(),
            ..Default::default()
        })
        .await
    }

    async fn fork_with(&self, request: wire::ForkMachineRequest) -> Result<wire::Machine, Status> {
        self.service
            .op_fork_machine(me(), request)
            .await
            .map(Response::into_inner)
    }

    async fn snapshot(
        &self,
        request_id: &str,
        source: &str,
        name: &str,
    ) -> Result<wire::Snapshot, Status> {
        self.snapshot_mode(
            request_id,
            source,
            name,
            wire::VolumeCheckpointMode::Unspecified,
        )
        .await
    }

    async fn snapshot_mode(
        &self,
        request_id: &str,
        source: &str,
        name: &str,
        volume_mode: wire::VolumeCheckpointMode,
    ) -> Result<wire::Snapshot, Status> {
        MachinesService::create_snapshot(
            &self.service,
            Request::new(wire::CreateSnapshotRequest {
                request_id: request_id.into(),
                source: source.into(),
                name: name.into(),
                timeout_ms: 0,
                volume_mode: volume_mode as i32,
                kind: wire::SnapshotKind::Memory as i32,
            }),
        )
        .await
        .map(Response::into_inner)
    }

    async fn disk_snapshot(
        &self,
        request_id: &str,
        source: &str,
        name: &str,
    ) -> Result<wire::Snapshot, Status> {
        self.service
            .op_create_snapshot(
                me(),
                wire::CreateSnapshotRequest {
                    request_id: request_id.into(),
                    source: source.into(),
                    name: name.into(),
                    kind: wire::SnapshotKind::Disk as i32,
                    ..Default::default()
                },
            )
            .await
            .map(Response::into_inner)
    }

    async fn start_from(&self, request_id: &str, snapshot: &str) -> Result<wire::Machine, Status> {
        self.start_with(wire::CreateMachineRequest {
            request_id: request_id.into(),
            snapshot: snapshot.into(),
            ..Default::default()
        })
        .await
    }

    async fn restore(
        &self,
        request_id: &str,
        snapshot: &str,
        name: &str,
    ) -> Result<wire::RestoreSnapshotResponse, Status> {
        MachinesService::restore_snapshot(
            &self.service,
            Request::new(wire::RestoreSnapshotRequest {
                request_id: request_id.into(),
                snapshot: snapshot.into(),
                snapshot_id: String::new(),
                name: name.into(),
                start_timeout_ms: 0,
            }),
        )
        .await
        .map(Response::into_inner)
    }

    async fn open_snapshot(&self, name: &str) -> Result<wire::Snapshot, Status> {
        self.service
            .op_get_snapshot(me(), snapshot_ref(name))
            .await
            .map(Response::into_inner)
    }

    async fn remove_snapshot(&self, name: &str) -> Result<wire::Snapshot, Status> {
        MachinesService::delete_snapshot(&self.service, Request::new(snapshot_ref(name)))
            .await
            .map(Response::into_inner)
    }

    /// The host's private directory for snapshots and captured views.
    fn scratch(&self) -> PathBuf {
        self.service.inner.as_ref().unwrap().scratch.clone()
    }

    /// Entries left under the snapshot directory.
    fn saved(&self) -> usize {
        fs::read_dir(self.scratch().join("snapshots"))
            .unwrap()
            .count()
    }

    /// Frozen views whose names still exist.
    fn views(&self) -> usize {
        fs::read_dir(self.scratch().join("captures")).map_or(0, |entries| entries.count())
    }

    async fn state(&self, id: &str) -> i32 {
        MachinesService::get_machine(&self.service, Request::new(machine_ref(id)))
            .await
            .unwrap()
            .into_inner()
            .state
    }

    async fn destroy(&self, id: &str) -> Result<wire::Machine, Status> {
        self.service
            .op_delete_machine(me(), machine_ref(id))
            .await
            .map(Response::into_inner)
    }

    async fn stop(&self, id: &str) -> Result<wire::Machine, Status> {
        MachinesService::stop_machine(&self.service, Request::new(machine_ref(id)))
            .await
            .map(Response::into_inner)
    }

    async fn exec(
        &self,
        request: wire::ExecMachineCommandRequest,
    ) -> Result<wire::ExecMachineCommandResponse, Status> {
        self.service
            .op_exec_machine_command(me(), request)
            .await
            .map(Response::into_inner)
    }

    async fn seal(&self, id: &str, disk_id: &str) -> Result<wire::Disk, Status> {
        MachinesService::seal_machine(
            &self.service,
            Request::new(wire::SealMachineRequest {
                machine_id: id.into(),
                disk_id: disk_id.into(),
                timeout_ms: 0,
                request_id: format!("seal-{id}-{disk_id}"),
            }),
        )
        .await
        .map(Response::into_inner)
    }

    /// Whether `base` is still pinned: removal takes an exclusive lock on its file.
    fn base_is_pinned(&self) -> bool {
        let file = fs::File::open(self.store.join("disks/base.qcow2")).unwrap();
        file.try_lock().is_err()
    }

    /// Whether the pin is released. A concurrent fork in another test can briefly hold a copy of
    /// the descriptor between fork and exec, so allow it a moment to go away.
    fn wait_unpinned(&self) -> bool {
        (0..200).any(|_| {
            let free = !self.base_is_pinned();
            if !free {
                std::thread::sleep(Duration::from_millis(10));
            }
            free
        })
    }
}

/// The requests that select a snapshot by name and id.
trait SnapshotKey {
    fn key(name: &str, id: &str) -> Self;
}
/// The requests that select a volume by name and id.
trait VolumeKey {
    fn key(name: &str, id: &str) -> Self;
}
/// The requests that select a machine by id.
trait MachineKey {
    fn key(id: &str) -> Self;
}
macro_rules! keys {
    ($($trait:ident: $($request:ty),*;)*) => {$($(
        impl $trait for $request {
            keys!(@body $trait);
        }
    )*)*};
    (@body SnapshotKey) => { fn key(name: &str, id: &str) -> Self { Self { name: name.into(), id: id.into() } } };
    (@body VolumeKey) => { fn key(name: &str, id: &str) -> Self { Self { name: name.into(), id: id.into() } } };
    (@body MachineKey) => { fn key(id: &str) -> Self { Self { machine_id: id.into() } } };
}
keys! {
    SnapshotKey: wire::GetSnapshotRequest, wire::DeleteSnapshotRequest;
    VolumeKey: wire::GetVolumeRequest, wire::DeleteVolumeRequest;
    MachineKey: wire::GetMachineRequest, wire::StopMachineRequest, wire::OwnMachineRequest, wire::DeleteMachineRequest;
}
fn snapshot_key<T: SnapshotKey>(name: &str, id: &str) -> T {
    T::key(name, id)
}
fn volume_key<T: VolumeKey>(name: &str, id: &str) -> T {
    T::key(name, id)
}
fn snapshot_ref<T: SnapshotKey>(name: &str) -> T {
    T::key(name, "")
}

fn facts(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(property, value)| ((*property).to_owned(), (*value).to_owned()))
        .collect()
}

fn machine_ref<T: MachineKey>(id: &str) -> T {
    T::key(id)
}

fn request() -> wire::CreateMachineRequest {
    wire::CreateMachineRequest {
        request_id: "r1".into(),
        name: String::new(),
        disk_id: "base".into(),
        cpus: Some(2),
        memory_mib: Some(512),
        network: None,
        nat: None,
        start_timeout_ms: 0,
        mounts: vec![],
        image: None,
        network_timeout_ms: 0,
        guest_tcp_port: 0,
        ..Default::default()
    }
}

fn dhcp(bridge: &str) -> wire::BridgeNetwork {
    wire::BridgeNetwork {
        bridge: bridge.into(),
        addressing: Some(wire::bridge_network::Addressing::Dhcp(
            wire::DhcpAddressing {},
        )),
    }
}

fn static_on(bridge: &str, address: &str, gateway: &str, dns: &[&str]) -> wire::BridgeNetwork {
    wire::BridgeNetwork {
        bridge: bridge.into(),
        addressing: Some(wire::bridge_network::Addressing::StaticIpv4(
            wire::StaticIpv4 {
                address: address.into(),
                gateway: gateway.into(),
                dns: dns.iter().map(|d| (*d).to_owned()).collect(),
            },
        )),
    }
}

/// A host offering `bridges`, with the TAP devices faked.
fn networked(bridges: &[&str], default: Option<&str>, nat: bool) -> Fixture {
    let f = fixture(bridges, 8);
    let f = Fixture {
        service: f.service.with_networks(
            default.map(str::to_owned),
            if nat { Nat::Available } else { Nat::Forbidden },
            true,
        ),
        ..f
    };
    #[cfg(target_os = "linux")]
    let f = Fixture {
        service: f.service.with_tap_source(fake_tap),
        ..f
    };
    f
}

/// A host whose service asks guests for isolated processes.
fn with_statistics(f: Fixture) -> Fixture {
    Fixture {
        service: f.service.with_foreground_guest_statistics(true),
        ..f
    }
}

fn held(f: &Fixture) -> usize {
    f.service
        .inner
        .as_ref()
        .unwrap()
        .addresses
        .lock()
        .unwrap()
        .len()
}

fn argv(args: &[&str]) -> wire::ExecMachineCommandRequest {
    wire::ExecMachineCommandRequest {
        argv: args.iter().map(|a| (*a).to_owned()).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_host_without_system_disks_answers_every_call_unimplemented() {
    let service = Service::unconfigured();
    let codes = [
        MachinesService::negotiate_capabilities(
            &service,
            Request::new(wire::NegotiateCapabilitiesRequest {}),
        )
        .await
        .unwrap_err(),
        MachinesService::get_disk(&service, Request::new(wire::GetDiskRequest::default()))
            .await
            .unwrap_err(),
        MachinesService::create_machine(&service, Request::new(request()))
            .await
            .unwrap_err(),
        MachinesService::get_machine(&service, Request::new(machine_ref("m")))
            .await
            .unwrap_err(),
        MachinesService::exec_machine_command(&service, Request::new(argv(&["true"])))
            .await
            .unwrap_err(),
        MachinesService::stop_machine(&service, Request::new(machine_ref("m")))
            .await
            .unwrap_err(),
        MachinesService::seal_machine(&service, Request::new(wire::SealMachineRequest::default()))
            .await
            .unwrap_err(),
        MachinesService::delete_machine(&service, Request::new(machine_ref("m")))
            .await
            .unwrap_err(),
        MachinesService::fork_machine(&service, Request::new(wire::ForkMachineRequest::default()))
            .await
            .unwrap_err(),
        MachinesService::create_snapshot(
            &service,
            Request::new(wire::CreateSnapshotRequest::default()),
        )
        .await
        .unwrap_err(),
        MachinesService::get_snapshot(&service, Request::new(wire::GetSnapshotRequest::default()))
            .await
            .unwrap_err(),
        MachinesService::delete_snapshot(
            &service,
            Request::new(wire::DeleteSnapshotRequest::default()),
        )
        .await
        .unwrap_err(),
        MachinesService::restore_snapshot(
            &service,
            Request::new(wire::RestoreSnapshotRequest::default()),
        )
        .await
        .unwrap_err(),
    ]
    .map(|status| status.code());
    assert_eq!(codes, [Code::Unimplemented; 13]);
}

#[tokio::test]
async fn negotiate_reports_the_approved_bridges() {
    let with = fixture(&["br0", "br1"], 1);
    let report = MachinesService::negotiate_capabilities(
        &with.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(report.system_disks && report.bridge_network);
    assert_eq!(report.bridges, ["br0", "br1"]);
    let without = fixture(&[], 1);
    let report = MachinesService::negotiate_capabilities(
        &without.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(report.system_disks && !report.bridge_network && report.bridges.is_empty());
}

#[tokio::test]
async fn open_disk_reports_the_generation_and_rejects_unknown_ones() {
    let f = fixture(&[], 1);
    let disk = MachinesService::get_disk(
        &f.service,
        Request::new(wire::GetDiskRequest {
            disk_id: "base".into(),
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert_eq!(
        (disk.disk_id.as_str(), disk.parent_id.as_str()),
        ("base", "")
    );
    assert_eq!(disk.digest.len(), 64);
    for (id, code) in [
        ("missing", Code::NotFound),
        ("../base", Code::InvalidArgument),
    ] {
        let error = MachinesService::get_disk(
            &f.service,
            Request::new(wire::GetDiskRequest { disk_id: id.into() }),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), code, "{id}");
    }
}

#[tokio::test]
async fn a_replayed_request_returns_the_original_machine_and_boots_once() {
    let f = fixture(&[], 4);
    let first = f.start("r1", "web").await.unwrap();
    assert_eq!(first.state, MachineState::Running as i32);
    assert_eq!(f.start("r1", "web").await.unwrap(), first);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 1);
    let error = f.start("r1", "other").await.unwrap_err();
    assert_eq!(error.code(), Code::AlreadyExists);
    let second = f.start("r2", "").await.unwrap();
    assert_ne!(second.machine_id, first.machine_id, "ids are host assigned");
    // A replay after the machine was destroyed still reports the original, now destroyed.
    f.destroy(&first.machine_id).await.unwrap();
    let replayed = f.start("r1", "web").await.unwrap();
    assert_eq!(
        (replayed.machine_id, replayed.state),
        (first.machine_id, MachineState::Destroyed as i32)
    );
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn absent_cpus_and_memory_select_the_documented_defaults() {
    let f = fixture(&[], 4);
    let sized = |cpus, memory_mib| MachineResources { cpus, memory_mib };
    for (id, cpus, memory_mib) in [
        ("a", None, None),
        ("b", Some(4), None),
        ("c", None, Some(2048)),
        ("d", Some(3), Some(1024)),
    ] {
        f.start_with(wire::CreateMachineRequest {
            request_id: id.into(),
            cpus,
            memory_mib,
            ..request()
        })
        .await
        .unwrap();
    }
    assert_eq!(
        *f.probe.boot_shapes.lock().unwrap(),
        [sized(1, 512), sized(4, 512), sized(1, 2048), sized(3, 1024)]
    );
}

#[tokio::test]
async fn explicit_zero_cpus_or_memory_is_rejected_before_boot() {
    let f = fixture(&[], 4);
    for request in [
        wire::CreateMachineRequest {
            cpus: Some(0),
            ..request()
        },
        wire::CreateMachineRequest {
            memory_mib: Some(0),
            ..request()
        },
    ] {
        let error = f.start_with(request.clone()).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{request:?}: {error}");
    }
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
}

#[test]
fn legacy_scalar_resources_preserve_wire_compatibility() {
    use prost::Message;
    #[derive(Clone, PartialEq, Message)]
    struct Legacy {
        #[prost(string, tag = "1")]
        request_id: String,
        #[prost(uint32, tag = "4")]
        cpus: u32,
        #[prost(uint32, tag = "5")]
        memory_mib: u32,
    }
    let bytes = Legacy {
        request_id: "r1".into(),
        cpus: 0,
        memory_mib: 0,
    }
    .encode_to_vec();
    let decoded = wire::CreateMachineRequest::decode(bytes.as_slice()).unwrap();
    assert_eq!((decoded.cpus, decoded.memory_mib), (None, None));

    let bytes = Legacy {
        request_id: "r2".into(),
        cpus: 4,
        memory_mib: 1024,
    }
    .encode_to_vec();
    let decoded = wire::CreateMachineRequest::decode(bytes.as_slice()).unwrap();
    assert_eq!((decoded.cpus, decoded.memory_mib), (Some(4), Some(1024)));
}

#[tokio::test]
async fn names_are_unique_among_live_machines_only() {
    let f = fixture(&[], 4);
    let web = f.start("r1", "web").await.unwrap();
    assert_eq!(
        f.start("r2", "web").await.unwrap_err().code(),
        Code::AlreadyExists
    );
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 1);
    f.destroy(&web.machine_id).await.unwrap();
    f.start("r3", "web").await.unwrap();
}

#[tokio::test]
async fn machine_ids_are_short_and_a_repeated_one_is_refused() {
    let f = fixture(&[], 4);
    let id = f.start("r1", "web").await.unwrap().machine_id;
    assert_eq!(id.len(), 12);
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    // The registered slot itself, offered again under another request, is a repeated ID.
    let inner = f.service.inner.as_ref().unwrap();
    let mut registry = inner.registry.lock().unwrap();
    let slot = registry.machines[&id].clone();
    slot.set(MachineState::Destroyed, String::new());
    let refused = inner.admit(&mut registry, &slot, "r2", String::new());
    assert_eq!(refused.err().unwrap().code(), Code::Aborted);
    assert!(Arc::ptr_eq(&registry.machines[&id], &slot));
    slot.set(MachineState::Running, String::new());
}

#[tokio::test]
async fn start_validates_input_before_booting() {
    let f = fixture(&["br0"], 4);
    let bad = [
        wire::CreateMachineRequest {
            request_id: String::new(),
            ..request()
        },
        wire::CreateMachineRequest {
            disk_id: String::new(),
            ..request()
        },
        wire::CreateMachineRequest {
            name: "a\nb".into(),
            ..request()
        },
        wire::CreateMachineRequest {
            start_timeout_ms: u32::MAX,
            ..request()
        },
        wire::CreateMachineRequest {
            network: Some(dhcp("br9")),
            ..request()
        },
        wire::CreateMachineRequest {
            disk_id: "../base".into(),
            ..request()
        },
    ];
    for request in bad {
        let error = f.start_with(request.clone()).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{request:?}: {error}");
    }
    let missing = wire::CreateMachineRequest {
        disk_id: "missing".into(),
        ..request()
    };
    assert_eq!(
        f.start_with(missing).await.unwrap_err().code(),
        Code::NotFound
    );
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
    // A failed request leaves no replay entry or reservation behind.
    f.start("r1", "").await.unwrap();
}

#[tokio::test]
async fn a_bridge_machine_reports_its_own_mac_and_no_network_reports_none() {
    let f = networked(&["br0"], None, false);
    let bridged = f
        .start_with(wire::CreateMachineRequest {
            network: Some(dhcp("br0")),
            ..request()
        })
        .await
        .unwrap();
    assert_eq!(bridged.mac.len(), 17);
    assert_eq!(f.start("r2", "").await.unwrap().mac, "");
}

#[tokio::test]
async fn the_machine_limit_counts_live_machines_and_frees_on_destroy() {
    let f = fixture(&[], 2);
    let a = f.start("r1", "").await.unwrap();
    f.start("r2", "").await.unwrap();
    assert_eq!(
        f.start("r3", "").await.unwrap_err().code(),
        Code::ResourceExhausted
    );
    f.destroy(&a.machine_id).await.unwrap();
    f.start("r3", "").await.unwrap();
}

#[tokio::test]
async fn exec_takes_argv_or_shell_and_bounds_output() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let with = |request: wire::ExecMachineCommandRequest| wire::ExecMachineCommandRequest {
        machine_id: id.clone(),
        ..request
    };
    let run = f.exec(with(argv(&["echo", "hi"]))).await.unwrap();
    assert_eq!(
        run.outcome,
        Some(wire::exec_machine_command_response::Outcome::Code(2))
    );
    assert_eq!(run.stdout, b"echo hi");
    let shell = f
        .exec(with(wire::ExecMachineCommandRequest {
            shell: "echo hi".into(),
            ..Default::default()
        }))
        .await
        .unwrap();
    assert_eq!(shell.stdout, b"/bin/sh -c echo hi");
    let capped = f
        .exec(with(wire::ExecMachineCommandRequest {
            max_output_bytes: 4,
            ..argv(&["echo", "hi"])
        }))
        .await
        .unwrap();
    assert_eq!(capped.stdout, b"echo");
    assert!(capped.stdout_truncated && !capped.stderr_truncated);
    for request in [
        wire::ExecMachineCommandRequest::default(),
        wire::ExecMachineCommandRequest {
            shell: "true".into(),
            ..argv(&["true"])
        },
        argv(&[""]),
        wire::ExecMachineCommandRequest {
            timeout_ms: u32::MAX,
            ..argv(&["true"])
        },
        wire::ExecMachineCommandRequest {
            max_output_bytes: u32::MAX,
            ..argv(&["true"])
        },
    ] {
        let error = f.exec(with(request)).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{error}");
    }
    let unknown = f
        .exec(wire::ExecMachineCommandRequest {
            machine_id: "nope".into(),
            ..argv(&["true"])
        })
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), Code::NotFound);
}

#[tokio::test]
async fn a_command_whose_caller_went_away_is_stopped_and_frees_the_machine() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let gone = tokio::time::timeout(
        Duration::from_millis(200),
        f.exec(wire::ExecMachineCommandRequest {
            machine_id: id.clone(),
            ..argv(&["hang"])
        }),
    )
    .await;
    assert!(gone.is_err(), "the command was still running");
    // The next command would wait for the lock for the full ten seconds otherwise.
    let started = Instant::now();
    let next = f
        .exec(wire::ExecMachineCommandRequest {
            machine_id: id.clone(),
            ..argv(&["true"])
        })
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(next.stdout, b"true");
    assert_eq!(f.probe.cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(
        f.stop(&id).await.unwrap().state,
        MachineState::Stopped as i32
    );
}

#[tokio::test]
async fn files_are_bounded_and_need_a_running_machine() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let inner = f.service.inner().unwrap();
    let header = |machine_id: &str, path: &str, mode: u32| wire::WriteFileHeader {
        machine_id: machine_id.into(),
        path: path.into(),
        mode,
    };
    let read = |machine_id: &str, path: &str, max_bytes: u64| {
        inner.read_file(
            me(),
            wire::DownloadMachineFileRequest {
                machine_id: machine_id.into(),
                path: path.into(),
                max_bytes,
            },
        )
    };
    let blob: Vec<u8> = (0..=255).collect();
    let written = inner.write_file(me(), header(&id, "/tmp/blob", 0o600), blob.clone());
    assert_eq!(written.unwrap().size_bytes, 256);
    assert_eq!(read(&id, "/tmp/blob", 0).unwrap(), blob);
    assert_eq!(
        read(&id, "/tmp/blob", 255).unwrap_err().code(),
        Code::ResourceExhausted
    );
    assert_eq!(
        read(&id, "/tmp/none", 0).unwrap_err().code(),
        Code::NotFound
    );
    assert_eq!(
        read("nope", "/tmp/blob", 0).unwrap_err().code(),
        Code::NotFound
    );
    for path in ["", "relative", "/a\0b"] {
        assert_eq!(
            read(&id, path, 0).unwrap_err().code(),
            Code::InvalidArgument,
            "{path:?}"
        );
    }
    assert_eq!(
        read(&id, "/tmp/blob", MAX_FILE + 1).unwrap_err().code(),
        Code::InvalidArgument
    );
    assert_eq!(
        inner
            .write_file(me(), header(&id, "/tmp/blob", 0o40000), Vec::new())
            .unwrap_err()
            .code(),
        Code::InvalidArgument
    );
    f.stop(&id).await.unwrap();
    assert_eq!(
        read(&id, "/tmp/blob", 0).unwrap_err().code(),
        Code::FailedPrecondition
    );
    assert_eq!(
        inner
            .write_file(me(), header(&id, "/tmp/blob", 0), Vec::new())
            .unwrap_err()
            .code(),
        Code::FailedPrecondition
    );
}

#[tokio::test]
async fn a_stopped_machine_keeps_its_disk_and_refuses_commands() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    assert_eq!(
        f.stop(&id).await.unwrap().state,
        MachineState::Stopped as i32
    );
    assert_eq!(
        f.stop(&id).await.unwrap().state,
        MachineState::Stopped as i32
    );
    assert!(f.base_is_pinned());
    let error = f
        .exec(wire::ExecMachineCommandRequest {
            machine_id: id.clone(),
            ..argv(&["true"])
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert_eq!(
        f.seal(&id, "next").await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    let inspected = MachinesService::get_machine(&f.service, Request::new(machine_ref(&id)))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(inspected.state, MachineState::Stopped as i32);
    f.destroy(&id).await.unwrap();
    assert!(f.wait_unpinned());
}

#[tokio::test]
async fn destroy_is_idempotent_releases_everything_and_rejects_unknown_ids() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    assert!(f.base_is_pinned());
    assert_eq!(
        f.destroy(&id).await.unwrap().state,
        MachineState::Destroyed as i32
    );
    assert_eq!(
        f.destroy(&id).await.unwrap().state,
        MachineState::Destroyed as i32
    );
    assert!(f.wait_unpinned());
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    assert_eq!(
        f.stop(&id).await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    assert_eq!(
        f.destroy("unknown").await.unwrap_err().code(),
        Code::NotFound
    );
}

#[tokio::test]
async fn an_unconfirmed_stop_reports_cleanup_failed_and_keeps_resources() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    f.probe.stop_fails.store(true, Ordering::SeqCst);
    let failed = f.destroy(&id).await.unwrap();
    assert_eq!(failed.state, MachineState::CleanupFailed as i32);
    assert_eq!(failed.cleanup_failure, "machine cleanup failed");
    assert!(f.base_is_pinned() && f.probe.live.load(Ordering::SeqCst) == 1);
    // Still counted against the limit.
    assert_eq!(
        f.start("r2", "").await.unwrap_err().code(),
        Code::ResourceExhausted
    );
    f.probe.stop_fails.store(false, Ordering::SeqCst);
    assert_eq!(
        f.destroy(&id).await.unwrap().state,
        MachineState::Destroyed as i32
    );
    assert!(f.wait_unpinned());
}

#[tokio::test]
async fn a_failed_boot_releases_its_reservation_and_allows_a_retry() {
    let f = fixture(&[], 1);
    *f.probe.boot_failure.lock().unwrap() = Some(false);
    let error = f.start("r1", "web").await.unwrap_err();
    assert_eq!(error.code(), Code::Internal);
    assert!(f.wait_unpinned() && f.probe.live.load(Ordering::SeqCst) == 0);
    // Same request_id, name and capacity are free again.
    f.start("r1", "web").await.unwrap();
}

#[tokio::test]
async fn a_failed_boot_that_cannot_clean_up_stays_destroyable() {
    let f = fixture(&[], 1);
    *f.probe.boot_failure.lock().unwrap() = Some(true);
    let error = f.start("r1", "").await.unwrap_err();
    assert_eq!(error.code(), Code::Internal);
    assert!(f.base_is_pinned() && f.probe.live.load(Ordering::SeqCst) == 1);
    let id = error
        .message()
        .split("machine ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap()
        .to_owned();
    assert_eq!(
        f.destroy(&id).await.unwrap().state,
        MachineState::Destroyed as i32
    );
    assert!(f.wait_unpinned());
}

#[tokio::test]
async fn seal_publishes_a_child_of_the_machines_disk() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let disk = f.seal(&id, "next").await.unwrap();
    assert_eq!(disk.disk_id, "next");
    assert_eq!(disk.digest.len(), 64);
    assert_eq!(*f.probe.parents.lock().unwrap(), ["base"]);
    let machine = MachinesService::get_machine(&f.service, Request::new(machine_ref(&id)))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(machine.state, MachineState::Stopped as i32);
}

#[tokio::test]
async fn a_seal_that_cannot_power_off_leaves_the_machine_running() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    f.probe.seal_fails.store(true, Ordering::SeqCst);
    assert_eq!(
        f.seal(&id, "next").await.unwrap_err().code(),
        Code::DeadlineExceeded
    );
    let machine = MachinesService::get_machine(&f.service, Request::new(machine_ref(&id)))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(machine.state, MachineState::Running as i32);
    for (disk_id, code) in [
        ("base", Code::AlreadyExists),
        ("../x", Code::InvalidArgument),
    ] {
        assert_eq!(
            f.seal(&id, disk_id).await.unwrap_err().code(),
            code,
            "{disk_id}"
        );
    }
}

#[tokio::test]
async fn a_cancelled_seal_finishes_whole_and_its_retry_returns_that_outcome() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    f.probe.seal_hold.store(true, Ordering::SeqCst);
    // The caller gives up while the guest is still powering off.
    tokio::select! {
        _ = f.seal(&id, "next") => panic!("the seal ended while the guest was held"),
        () = async {
            while !f.probe.seal_entered.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        } => {}
    }
    f.probe.seal_hold.store(false, Ordering::SeqCst);
    // The work was not abandoned halfway: the retry waits for it and gets its one result.
    let disk = f.seal(&id, "next").await.unwrap();
    assert_eq!(disk.disk_id, "next");
    assert_eq!(f.probe.parents.lock().unwrap().len(), 1);
    assert_eq!(f.state(&id).await, MachineState::Stopped as i32);
    let store = SystemDiskStore::open(&f.store).unwrap();
    assert_eq!(store.manifest("next").unwrap().id, "next");
}

#[tokio::test]
async fn a_seal_that_fails_publishes_nothing_even_when_retried_after_a_force_stop() {
    let f = fixture(&[], 2);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let store = SystemDiskStore::open(&f.store).unwrap();
    // The guest never powers off: it keeps running and nothing is published.
    f.probe.seal_fails.store(true, Ordering::SeqCst);
    assert_eq!(code_of(f.seal(&id, "next").await), Code::DeadlineExceeded);
    assert_eq!(f.state(&id).await, MachineState::Running as i32);
    assert!(store.manifest("next").is_err());
    // After a force-stop the machine is not running, so a second seal is refused without
    // reaching the guest, even though the guest would now power off.
    f.stop(&id).await.unwrap();
    f.probe.seal_fails.store(false, Ordering::SeqCst);
    assert_eq!(code_of(f.seal(&id, "next").await), Code::FailedPrecondition);
    assert_eq!(f.probe.parents.lock().unwrap().len(), 1);
    assert!(store.manifest("next").is_err());
    // A seal that fails after the guest powered off leaves the machine stopped, with no disk.
    let again = f.start("r2", "").await.unwrap().machine_id;
    f.probe.seal_fails.store(true, Ordering::SeqCst);
    f.probe.seal_powered_off.store(true, Ordering::SeqCst);
    assert_eq!(
        code_of(f.seal(&again, "next").await),
        Code::DeadlineExceeded
    );
    assert_eq!(f.state(&again).await, MachineState::Stopped as i32);
    assert!(store.manifest("next").is_err());
    assert_eq!(
        code_of(f.seal(&again, "next").await),
        Code::FailedPrecondition
    );
}

#[tokio::test]
async fn dropping_the_host_drops_running_machines() {
    let f = fixture(&[], 2);
    f.start("r1", "").await.unwrap();
    f.start("r2", "").await.unwrap();
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 2);
    let probe = f.probe.clone();
    drop(f);
    assert_eq!(probe.live.load(Ordering::SeqCst), 0);
}

#[test]
fn captured_output_stops_at_its_cap_and_says_so() {
    let mut capture = Capture::new(5);
    capture.push(b"abc");
    assert!(!capture.truncated);
    capture.push(b"defg");
    capture.push(b"h");
    assert_eq!(
        (capture.bytes.as_slice(), capture.truncated),
        (&b"abcde"[..], true)
    );
    let mut exact = Capture::new(2);
    exact.push(b"ab");
    assert!(!exact.truncated);
}

fn code_of<T>(result: Result<T, Status>) -> Code {
    result.err().expect("the call fails").code()
}

/// The reason of a failure and its structured details; fails when it carries none.
fn reason_and_metadata(status: &Status) -> (String, BTreeMap<String, String>) {
    reason::details(status).unwrap_or_else(|| panic!("{status} carries no ErrorInfo"))
}

fn reason_of(status: &Status) -> String {
    reason_and_metadata(status).0
}

fn assert_reason(status: &Status, reason: &str, metadata: &[(&str, &str)]) {
    let expected = metadata
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    assert_eq!(reason_and_metadata(status), (reason.to_owned(), expected));
}

#[tokio::test]
async fn a_fork_boots_a_child_twice_inherits_the_shape_and_leaves_the_source_running() {
    let f = fixture(&[], 4);
    let source = f.start("r1", "web").await.unwrap();
    let child = f.fork("f1", "web", "").await.unwrap();
    assert_ne!(child.machine_id, source.machine_id);
    assert_eq!(
        (child.name.as_str(), child.state, child.disk_id.as_str()),
        ("", MachineState::Running as i32, "base"),
        "the name is never inherited"
    );
    assert_eq!(
        f.state(&source.machine_id).await,
        MachineState::Running as i32
    );
    let shape = MachineResources {
        cpus: 2,
        memory_mib: 512,
    };
    assert_eq!(
        *f.probe.view_boot_args.lock().unwrap(),
        [(shape, false), (shape, false)]
    );
    let commands = f.probe.commands.lock().unwrap().clone();
    assert_eq!(commands[0], "sync");
    assert!(commands[1].contains("/etc/machine-id") && commands[1].contains("ssh_host_"));
    // Source and child both answer.
    for id in [&source.machine_id, &child.machine_id] {
        f.exec(wire::ExecMachineCommandRequest {
            machine_id: id.clone(),
            ..argv(&["true"])
        })
        .await
        .unwrap();
    }
    // Forking by ID, with overrides and a name of its own.
    let sized = f
        .fork_with(wire::ForkMachineRequest {
            request_id: "f2".into(),
            source: source.machine_id.clone(),
            name: "big".into(),
            cpus: 4,
            memory_mib: 1024,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(sized.name, "big");
    assert_eq!(
        f.probe.view_boot_args.lock().unwrap()[3].0,
        MachineResources {
            cpus: 4,
            memory_mib: 1024
        }
    );
    // A child that inherited from a fork inherits what it was started with.
    f.fork("f3", &child.machine_id, "").await.unwrap();
    assert_eq!(f.probe.view_boot_args.lock().unwrap()[4].0, shape);
}

#[tokio::test]
async fn a_fork_source_must_be_one_running_unbridged_machine() {
    let f = networked(&["br0"], None, false);
    let web = f.start("r1", "web").await.unwrap();
    // The second machine is named like the first one's ID.
    f.start("r2", &web.machine_id).await.unwrap();
    assert_eq!(
        code_of(f.fork("f1", &web.machine_id, "").await),
        Code::InvalidArgument
    );
    assert_eq!(code_of(f.fork("f2", "nobody", "").await), Code::NotFound);
    assert_eq!(code_of(f.fork("f3", "", "").await), Code::InvalidArgument);
    let bridged = f
        .start_with(wire::CreateMachineRequest {
            request_id: "r3".into(),
            name: "net".into(),
            network: Some(dhcp("br0")),
            ..request()
        })
        .await
        .unwrap();
    assert_eq!(
        code_of(f.fork("f4", &bridged.machine_id, "").await),
        Code::FailedPrecondition
    );
    f.stop(&web.machine_id).await.unwrap();
    assert_eq!(
        code_of(f.fork("f5", "web", "").await),
        Code::FailedPrecondition
    );
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 0);
    assert_eq!(f.probe.view_boots.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_fork_is_refused_when_the_host_cannot_capture_a_running_disk() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    f.probe.no_capture.store(true, Ordering::SeqCst);
    let report = MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!report.live_disk_capture);
    let error = f.fork("f1", "web", "").await.unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(error.message().contains("live disk capture"));
    assert_eq!(
        f.probe.boots.load(Ordering::SeqCst),
        1,
        "no original base boot"
    );
    f.probe.no_capture.store(false, Ordering::SeqCst);
    f.fork("f1", "web", "").await.unwrap();
}

#[tokio::test]
async fn a_host_of_image_machines_refuses_the_rest_by_name_before_creating_anything() {
    let f = fixture(&["br0"], 4);
    f.probe.limited.store(true, Ordering::SeqCst);
    f.probe.no_capture.store(true, Ordering::SeqCst);
    let report = MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!report.system_disks && !report.volumes && report.images);

    let of_image = |request_id: &str| wire::CreateMachineRequest {
        request_id: request_id.into(),
        image: Some(wire::ImageRef::default()),
        ..Default::default()
    };
    let refusals = [
        (f.start("r1", "web").await.err(), "system disks"),
        (f.start_from("r2", "ready").await.err(), "snapshots"),
        (
            f.start_with(wire::CreateMachineRequest {
                network: Some(dhcp("br0")),
                ..of_image("r3")
            })
            .await
            .err(),
            "bridges",
        ),
        (
            f.start_with(wire::CreateMachineRequest {
                mounts: vec![wire::Mount::default()],
                ..of_image("r4")
            })
            .await
            .err(),
            "shared directories",
        ),
        (
            f.service
                .op_create_volume(me(), wire::CreateVolumeRequest::default())
                .await
                .err(),
            "shared directories",
        ),
        (f.fork("f1", "web", "").await.err(), "forks"),
        (
            f.service
                .op_seal_machine(me(), wire::SealMachineRequest::default())
                .await
                .err(),
            "system disks",
        ),
        (
            f.service
                .op_publish_machine_image(me(), wire::PublishMachineImageRequest::default())
                .await
                .err(),
            "images of machines",
        ),
        (f.disk_snapshot("s1", "web", "a").await.err(), "snapshots"),
        (f.restore("s2", "a", "").await.err(), "memory snapshots"),
        (
            f.service
                .build_image_stream(me(), tokio_stream::empty())
                .await
                .err(),
            "image builds",
        ),
    ];
    for (refusal, feature) in refusals {
        let error = refusal.expect(feature);
        assert_eq!(error.code(), Code::FailedPrecondition, "{feature}");
        assert_eq!(
            error.message(),
            format!("{feature} are not available on macOS")
        );
    }
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_host_of_image_machines_that_copies_disks_refuses_only_the_memory() {
    let f = fixture(&[], 4);
    f.probe.limited.store(true, Ordering::SeqCst);
    let report = MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(report.disk_snapshots && report.live_disk_capture && !report.memory_checkpoint);

    // They get as far as looking for the machine.
    assert_eq!(code_of(f.fork("f1", "web", "").await), Code::NotFound);
    assert_eq!(
        code_of(f.disk_snapshot("s1", "web", "a").await),
        Code::NotFound
    );
    for refused in [
        f.snapshot("s2", "web", "a").await.err(),
        f.restore("s3", "a", "").await.err(),
    ] {
        assert_eq!(
            refused.unwrap().message(),
            "memory snapshots are not available on macOS"
        );
    }
}

#[tokio::test]
async fn a_fork_obeys_names_capacity_and_the_bridge_policy() {
    let f = fixture(&["br0"], 3);
    f.start("r1", "web").await.unwrap();
    assert_eq!(
        code_of(f.fork("f1", "web", "web").await),
        Code::AlreadyExists
    );
    let child = f
        .fork_with(wire::ForkMachineRequest {
            request_id: "f2".into(),
            source: "web".into(),
            name: "kid".into(),
            network: Some(dhcp("br0")),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!child.mac.is_empty());
    let attached: Vec<bool> = f
        .probe
        .view_boot_args
        .lock()
        .unwrap()
        .iter()
        .map(|(_, bridge)| *bridge)
        .collect();
    assert_eq!(
        attached,
        [false, true],
        "the network arrives after the identity reset"
    );
    assert_eq!(
        code_of(f.fork("f3", "web", "kid").await),
        Code::AlreadyExists
    );
    assert_eq!(
        code_of(
            f.fork_with(wire::ForkMachineRequest {
                request_id: "f4".into(),
                source: "web".into(),
                network: Some(dhcp("br9")),
                ..Default::default()
            })
            .await
        ),
        Code::InvalidArgument
    );
    f.fork("f5", "web", "").await.unwrap();
    assert_eq!(
        code_of(f.fork("f6", "web", "").await),
        Code::ResourceExhausted
    );
    // Capacity and names count live machines only.
    f.destroy(&child.machine_id).await.unwrap();
    f.fork("f7", "web", "kid").await.unwrap();
}

#[tokio::test]
async fn concurrent_forks_with_one_name_let_exactly_one_win() {
    let f = fixture(&[], 8);
    f.start("r1", "web").await.unwrap();
    let (a, b, c) = tokio::join!(
        f.fork("fa", "web", "kid"),
        f.fork("fb", "web", "kid"),
        f.fork("fc", "web", "kid"),
    );
    let results = [a, b, c];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    for failed in results.iter().filter_map(|r| r.as_ref().err()) {
        assert_eq!(failed.code(), Code::AlreadyExists);
    }
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 1);
    // Distinct names do all fork, and each capture freezes the source once.
    let (a, b) = tokio::join!(f.fork("fd", "web", "one"), f.fork("fe", "web", "two"));
    a.unwrap();
    b.unwrap();
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn a_replayed_fork_returns_its_child_and_a_changed_one_is_refused() {
    let f = fixture(&[], 8);
    let web = f.start("r1", "web").await.unwrap();
    let first = f.fork("f1", "web", "kid").await.unwrap();
    // The same input, by name or by the ID it resolved to.
    assert_eq!(f.fork("f1", "web", "kid").await.unwrap(), first);
    assert_eq!(f.fork("f1", &web.machine_id, "kid").await.unwrap(), first);
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 1);
    for changed in [
        f.fork("f1", "web", "other").await,
        f.fork("f1", "kid", "kid").await,
        f.fork_with(wire::ForkMachineRequest {
            request_id: "f1".into(),
            source: "web".into(),
            name: "kid".into(),
            cpus: 3,
            ..Default::default()
        })
        .await,
    ] {
        assert_eq!(code_of(changed), Code::AlreadyExists);
    }
    // A Start with the same request_id is different input too.
    assert_eq!(code_of(f.start("f1", "web2").await), Code::AlreadyExists);
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_fork_whose_quiesce_fails_registers_nothing_and_keeps_the_source_running() {
    let f = fixture(&[], 2);
    let web = f.start("r1", "web").await.unwrap();
    *f.probe.failing.lock().unwrap() = Some("sync");
    assert_eq!(code_of(f.fork("f1", "web", "kid").await), Code::Internal);
    *f.probe.failing.lock().unwrap() = None;
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 0);
    assert_eq!(f.state(&web.machine_id).await, MachineState::Running as i32);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    // Name, capacity and request_id are free again.
    f.fork("f1", "web", "kid").await.unwrap();
}

#[tokio::test]
async fn a_fork_that_cannot_reset_the_identity_fails_closed() {
    let f = fixture(&["br0"], 2);
    let web = f.start("r1", "web").await.unwrap();
    *f.probe.failing.lock().unwrap() = Some("machine-id");
    let error = f
        .fork_with(wire::ForkMachineRequest {
            request_id: "f1".into(),
            source: "web".into(),
            name: "kid".into(),
            network: Some(dhcp("br0")),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::Internal);
    *f.probe.failing.lock().unwrap() = None;
    // Only the first boot happened, without a network; the child is gone.
    assert_eq!(f.probe.view_boot_args.lock().unwrap().len(), 1);
    assert!(!f.probe.view_boot_args.lock().unwrap()[0].1);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    assert_eq!(f.state(&web.machine_id).await, MachineState::Running as i32);
    // Only the view the source itself still uses is left.
    assert_eq!(f.views(), 1);
    f.fork("f1", "web", "kid").await.unwrap();
}

#[tokio::test]
async fn a_fork_whose_second_boot_fails_leaves_no_machine_or_view_behind() {
    let f = fixture(&[], 2);
    f.start("r1", "web").await.unwrap();
    *f.probe.view_boot_failure.lock().unwrap() = Some((1, false));
    assert_eq!(code_of(f.fork("f1", "web", "kid").await), Code::Internal);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    assert_eq!(f.views(), 1);
    f.fork("f1", "web", "kid").await.unwrap();
}

#[tokio::test]
async fn a_fork_that_cannot_clean_up_stays_destroyable() {
    let f = fixture(&[], 3);
    let web = f.start("r1", "web").await.unwrap();
    *f.probe.view_boot_failure.lock().unwrap() = Some((1, true));
    let error = f.fork("f1", "web", "kid").await.unwrap_err();
    assert_eq!(error.code(), Code::Internal);
    let id = error
        .message()
        .split("machine ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap()
        .to_owned();
    assert_eq!(f.state(&id).await, MachineState::CleanupFailed as i32);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 2);
    f.destroy(&id).await.unwrap();
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    assert_eq!(f.state(&web.machine_id).await, MachineState::Running as i32);
    // A stop that cannot be confirmed during the identity reset is retained the same way.
    f.probe.stop_fails.store(true, Ordering::SeqCst);
    *f.probe.failing.lock().unwrap() = Some("machine-id");
    let error = f.fork("f2", "web", "").await.unwrap_err();
    assert!(error.message().contains("keeps its resources"));
    f.probe.stop_fails.store(false, Ordering::SeqCst);
    *f.probe.failing.lock().unwrap() = None;
}

#[tokio::test]
async fn children_and_source_are_independent_and_views_go_with_the_last_of_them() {
    let f = fixture(&[], 4);
    let web = f.start("r1", "web").await.unwrap();
    let a = f.fork("f1", "web", "a").await.unwrap();
    let b = f.fork("f2", "web", "b").await.unwrap();
    assert!(f.views() > 0 && f.base_is_pinned());
    // Destroying the source touches neither child.
    f.destroy(&web.machine_id).await.unwrap();
    for id in [&a.machine_id, &b.machine_id] {
        assert_eq!(f.state(id).await, MachineState::Running as i32);
    }
    assert!(f.views() > 0 && f.base_is_pinned());
    // A child that is gone does not take its sibling's disk with it.
    f.destroy(&a.machine_id).await.unwrap();
    assert_eq!(f.state(&b.machine_id).await, MachineState::Running as i32);
    assert!(f.views() > 0);
    f.destroy(&b.machine_id).await.unwrap();
    assert_eq!(f.views(), 0);
    assert!(f.wait_unpinned());
}

#[tokio::test]
async fn a_captured_source_and_a_fork_cannot_be_sealed() {
    let f = fixture(&[], 4);
    let web = f.start("r1", "web").await.unwrap();
    let sealable = f.start("r2", "plain").await.unwrap();
    let child = f.fork("f1", "web", "").await.unwrap();
    for id in [&web.machine_id, &child.machine_id] {
        assert_eq!(code_of(f.seal(id, "next").await), Code::FailedPrecondition);
    }
    assert!(f.probe.parents.lock().unwrap().is_empty());
    f.seal(&sealable.machine_id, "next").await.unwrap();
}

fn restart_facts(f: &Fixture, pairs: &[(&str, &str)]) {
    *f.probe.facts.lock().unwrap() = facts(pairs);
}

#[tokio::test]
async fn negotiate_reports_memory_checkpoints_only_with_both_capabilities() {
    let report = |f: &Fixture| {
        let service = f.service.clone();
        async move {
            MachinesService::negotiate_capabilities(
                &service,
                Request::new(wire::NegotiateCapabilitiesRequest {}),
            )
            .await
            .unwrap()
            .into_inner()
        }
    };
    let f = fixture(&[], 1);
    assert!(report(&f).await.memory_checkpoint);
    f.probe.no_memory.store(true, Ordering::SeqCst);
    assert!(!report(&f).await.memory_checkpoint);
    f.probe.no_memory.store(false, Ordering::SeqCst);
    f.probe.no_capture.store(true, Ordering::SeqCst);
    assert!(!report(&f).await.memory_checkpoint);
}

#[tokio::test]
async fn unavailable_memory_checkpoints_fail_snapshot_and_restore() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    f.probe.no_memory.store(true, Ordering::SeqCst);
    for error in [
        f.snapshot("s2", "web", "other").await.unwrap_err(),
        f.restore("x1", "snap", "").await.map(|_| ()).unwrap_err(),
    ] {
        assert_eq!(error.code(), Code::FailedPrecondition);
        assert!(error.message().contains("unavailable"), "{error}");
    }
    assert_eq!(f.saved(), 1);
}

#[tokio::test]
async fn a_snapshot_records_the_machine_and_keeps_it_running() {
    let f = fixture(&[], 4);
    let web = f.start("r1", "web").await.unwrap();
    let snap = f.snapshot("s1", "web", "snap").await.unwrap();
    assert_eq!(
        (
            snap.name.as_str(),
            snap.source_machine_id.as_str(),
            snap.disk_id.as_str(),
            snap.cpus,
            snap.memory_mib,
            snap.contains_memory
        ),
        ("snap", web.machine_id.as_str(), "base", 2, 512, true)
    );
    assert!(snap.create_time.is_some_and(|at| at.seconds > 0));
    let recorded: Vec<_> = snap
        .compatibility
        .iter()
        .map(|fact| (fact.property.as_str(), fact.value.as_str()))
        .collect();
    assert_eq!(recorded, [("cpu", "host"), ("qemu", "11.0")]);
    assert_eq!(f.open_snapshot("snap").await.unwrap(), snap);
    let uid = me().0;
    assert!(
        f.scratch()
            .join(format!("snapshots/{uid}+snap/memory.img"))
            .is_file()
    );
    assert_eq!(f.probe.commands.lock().unwrap()[0], "sync");
    assert_eq!(f.state(&web.machine_id).await, MachineState::Running as i32);
    // The machine moved onto a new layer, so it can no longer be sealed.
    assert_eq!(
        code_of(f.seal(&web.machine_id, "next").await),
        Code::FailedPrecondition
    );
    assert_eq!(
        code_of(f.snapshot("s2", "nobody", "x").await),
        Code::NotFound
    );
}

#[tokio::test]
async fn a_snapshot_of_a_fork_reports_no_disk() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    let child = f.fork("f1", "web", "child").await.unwrap();
    let snap = f.snapshot("s1", &child.machine_id, "snap").await.unwrap();
    assert_eq!(snap.disk_id, "");
    // The chain still runs through the base, which stays pinned.
    f.destroy(&child.machine_id).await.unwrap();
    assert!(f.base_is_pinned());
}

#[tokio::test]
async fn a_bridged_or_stopped_source_cannot_be_snapshotted_and_leaves_nothing() {
    let f = networked(&["br0"], None, false);
    let bridged = f
        .start_with(wire::CreateMachineRequest {
            name: "net".into(),
            network: Some(dhcp("br0")),
            ..request()
        })
        .await
        .unwrap();
    let error = f
        .snapshot("s1", &bridged.machine_id, "snap")
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(error.message().contains("bridge"), "{error}");
    let stopped = f.start("r2", "idle").await.unwrap();
    f.stop(&stopped.machine_id).await.unwrap();
    assert_eq!(
        code_of(f.snapshot("s2", "idle", "snap").await),
        Code::FailedPrecondition
    );
    assert_eq!((f.saved(), f.views()), (0, 0));
    assert_eq!(f.probe.checkpoints.load(Ordering::SeqCst), 0);
    // The name was released.
    f.start("r3", "plain").await.unwrap();
    f.snapshot("s3", "plain", "snap").await.unwrap();
}

#[tokio::test]
async fn snapshot_names_are_valid_and_unique() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    for name in ["", "../x", "a/b", ".hidden"] {
        assert_eq!(
            code_of(f.snapshot("s0", "web", name).await),
            Code::InvalidArgument,
            "{name:?}"
        );
    }
    f.snapshot("s1", "web", "snap").await.unwrap();
    assert_eq!(
        code_of(f.snapshot("s2", "web", "snap").await),
        Code::AlreadyExists
    );
    assert_eq!(f.saved(), 1);
}

#[tokio::test]
async fn concurrent_snapshots_of_one_name_admit_one() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    f.start("r2", "db").await.unwrap();
    let (a, b) = tokio::join!(
        f.snapshot("s1", "web", "snap"),
        f.snapshot("s2", "db", "snap")
    );
    let codes = [a.map(|_| ()), b.map(|_| ())].map(|r| r.err().map(|e| e.code()));
    assert_eq!(codes.iter().filter(|code| code.is_none()).count(), 1);
    assert!(codes.contains(&Some(Code::AlreadyExists)));
    assert_eq!(f.saved(), 1);
    assert_eq!(f.probe.checkpoints.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_replayed_snapshot_returns_the_original_and_a_changed_one_conflicts() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    let first = f.snapshot("s1", "web", "snap").await.unwrap();
    assert_eq!(f.snapshot("s1", "web", "snap").await.unwrap(), first);
    assert_eq!(f.probe.checkpoints.load(Ordering::SeqCst), 1);
    assert_eq!(
        code_of(f.snapshot("s1", "web", "other").await),
        Code::AlreadyExists
    );
    assert_eq!(f.saved(), 1);
}

#[tokio::test]
async fn a_failed_sync_or_checkpoint_leaves_nothing_and_the_source_running() {
    let f = fixture(&[], 4);
    let web = f.start("r1", "web").await.unwrap();
    *f.probe.failing.lock().unwrap() = Some("sync");
    assert_eq!(
        code_of(f.snapshot("s1", "web", "snap").await),
        Code::Internal
    );
    *f.probe.failing.lock().unwrap() = None;
    assert_eq!(f.probe.checkpoints.load(Ordering::SeqCst), 0);
    f.probe.checkpoint_fails.store(true, Ordering::SeqCst);
    assert_eq!(
        code_of(f.snapshot("s2", "web", "snap").await),
        Code::Internal
    );
    assert_eq!(f.saved(), 0);
    assert_eq!(f.state(&web.machine_id).await, MachineState::Running as i32);
    assert_eq!(code_of(f.open_snapshot("snap").await), Code::NotFound);
    f.probe.checkpoint_fails.store(false, Ordering::SeqCst);
    // Neither the name nor the request ids stayed reserved.
    f.snapshot("s1", "web", "snap").await.unwrap();
    // Only the source's own layer chain keeps a view; the failed snapshot holds none.
    f.remove_snapshot("snap").await.unwrap();
    f.destroy(&web.machine_id).await.unwrap();
    assert_eq!(f.views(), 0);
}

#[tokio::test]
async fn removing_a_snapshot_deletes_its_files_but_not_the_restored_machines() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    let a = f.restore("x1", "snap", "a").await.unwrap().machine.unwrap();
    let b = f.restore("x2", "snap", "b").await.unwrap().machine.unwrap();
    assert_eq!(f.remove_snapshot("snap").await.unwrap().name, "snap");
    assert_eq!(f.saved(), 0);
    assert_eq!(code_of(f.open_snapshot("snap").await), Code::NotFound);
    assert_eq!(code_of(f.remove_snapshot("snap").await), Code::NotFound);
    assert_eq!(
        code_of(f.restore("x3", "snap", "").await.map(|_| ())),
        Code::NotFound
    );
    for id in [&a.machine_id, &b.machine_id] {
        assert_eq!(f.state(id).await, MachineState::Running as i32);
        let run = f
            .exec(wire::ExecMachineCommandRequest {
                machine_id: id.clone(),
                ..argv(&["true"])
            })
            .await
            .unwrap();
        assert!(run.outcome.is_some());
    }
    assert!(f.views() > 0 && f.base_is_pinned());
    // The name is free for a new snapshot.
    f.snapshot("s9", "web", "snap").await.unwrap();
}

#[tokio::test]
async fn nothing_remains_once_snapshot_source_and_restores_are_gone() {
    let f = fixture(&[], 4);
    let web = f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    let a = f.restore("x1", "snap", "").await.unwrap().machine.unwrap();
    // The snapshot outlives its source.
    f.destroy(&web.machine_id).await.unwrap();
    assert_eq!(f.open_snapshot("snap").await.unwrap().name, "snap");
    let b = f.restore("x2", "snap", "").await.unwrap().machine.unwrap();
    f.remove_snapshot("snap").await.unwrap();
    assert!(f.views() > 0);
    f.destroy(&a.machine_id).await.unwrap();
    assert!(f.views() > 0);
    f.destroy(&b.machine_id).await.unwrap();
    assert_eq!((f.views(), f.saved()), (0, 0));
    assert!(f.wait_unpinned());
}

#[tokio::test]
async fn a_restore_names_the_first_incompatible_property_and_starts_nothing() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    let boots = f.probe.boots.load(Ordering::SeqCst);
    for (now, property) in [
        (vec![("cpu", "host"), ("qemu", "12.0")], "qemu"),
        (vec![("cpu", "other"), ("qemu", "12.0")], "cpu"),
        (vec![("cpu", "host")], "qemu"),
        (
            vec![("cpu", "host"), ("machine", "q35"), ("qemu", "11.0")],
            "machine",
        ),
    ] {
        restart_facts(&f, &now);
        let error = f.restore("x1", "snap", "r").await.map(|_| ()).unwrap_err();
        assert_eq!(error.code(), Code::FailedPrecondition);
        assert_eq!(
            error.message(),
            format!("incompatible snapshot: {property}")
        );
        assert_reason(&error, "incompatible_snapshot", &[("property", property)]);
    }
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), boots);
    assert_eq!(f.probe.restores.load(Ordering::SeqCst), 0);
    // The name and the request id were never reserved.
    restart_facts(&f, &[("cpu", "host"), ("qemu", "11.0")]);
    f.restore("x1", "snap", "r").await.unwrap();
}

#[tokio::test]
async fn two_restores_are_independent_machines_that_can_be_forked_and_snapshotted() {
    let f = fixture(&[], 8);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    let a = f.restore("x1", "snap", "a").await.unwrap();
    let b = f.restore("x2", "snap", "b").await.unwrap();
    let (ma, mb) = (a.machine.unwrap(), b.machine.unwrap());
    assert_ne!(ma.machine_id, mb.machine_id);
    assert_eq!(
        (ma.name.as_str(), ma.disk_id.as_str(), ma.mac.as_str()),
        ("a", "base", "")
    );
    assert_eq!(ma.state, MachineState::Running as i32);
    assert_eq!(
        a.shared_identity,
        [
            "machine-id",
            "ssh-host-keys",
            "hostname",
            "boot-id",
            "entropy"
        ]
    );
    let shape = MachineResources {
        cpus: 2,
        memory_mib: 512,
    };
    assert_eq!(*f.probe.restore_args.lock().unwrap(), [shape, shape]);
    assert_eq!(
        code_of(f.seal(&ma.machine_id, "next").await),
        Code::FailedPrecondition
    );
    f.destroy(&ma.machine_id).await.unwrap();
    assert_eq!(f.state(&mb.machine_id).await, MachineState::Running as i32);
    f.fork("f1", &mb.machine_id, "child").await.unwrap();
    let again = f.snapshot("s2", &mb.machine_id, "second").await.unwrap();
    assert_eq!(again.disk_id, "");
    f.restore("x3", "second", "c").await.unwrap();
}

#[tokio::test]
async fn nat_connections_are_never_carried_into_a_restore_or_a_fork() {
    let f = networked(&["br0"], None, true);
    let nat = f
        .start_with(wire::CreateMachineRequest {
            request_id: "n".into(),
            name: "nat".into(),
            nat: Some(wire::NatNetwork {}),
            ..request()
        })
        .await
        .unwrap();
    // Open connections cannot be saved, so a NAT machine has no memory snapshot at all.
    let error = f.snapshot("s1", "nat", "snap").await.unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(error.message().contains("NAT"), "{error}");
    assert_eq!(
        (f.saved(), f.probe.checkpoints.load(Ordering::SeqCst)),
        (0, 0)
    );
    // A restore resumes memory without any network device: there is no host-side NAT state
    // left to inherit, so the guest finds its connections closed.
    f.start("r2", "web").await.unwrap();
    f.snapshot("s2", "web", "web-snap").await.unwrap();
    let networks = f.probe.networks.lock().unwrap().len();
    let restored = f
        .restore("x1", "web-snap", "")
        .await
        .unwrap()
        .machine
        .unwrap();
    assert!(restored.network.is_none());
    assert_eq!(f.probe.networks.lock().unwrap().len(), networks);
    // A fork cold-boots a child: it never takes over the source's connections, and a NAT child
    // gets a user-mode network of its own, attached only to its second boot.
    let boots = f.probe.boots.load(Ordering::SeqCst);
    let child = f
        .fork_with(wire::ForkMachineRequest {
            request_id: "f1".into(),
            source: "nat".into(),
            nat: Some(wire::NatNetwork {}),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(status_of_machine(&child).mode, "nat");
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), boots + 2);
    let attached: Vec<bool> = f
        .probe
        .view_boot_args
        .lock()
        .unwrap()
        .iter()
        .map(|(_, network)| *network)
        .collect();
    assert_eq!(attached, [false, true]);
    assert_eq!(f.state(&nat.machine_id).await, MachineState::Running as i32);
    // Without a request for NAT the child is offline, whatever its source had.
    let offline = f.fork("f2", "nat", "").await.unwrap();
    assert!(offline.network.is_none());
}

#[tokio::test]
async fn a_replayed_restore_returns_the_original_machine_and_names_are_unique() {
    let f = fixture(&[], 8);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    let first = f.restore("x1", "snap", "a").await.unwrap();
    let boots = f.probe.restores.load(Ordering::SeqCst);
    let replay = f.restore("x1", "snap", "a").await.unwrap();
    assert_eq!(replay, first);
    assert_eq!(f.probe.restores.load(Ordering::SeqCst), boots);
    assert_eq!(
        code_of(f.restore("x1", "snap", "b").await.map(|_| ())),
        Code::AlreadyExists
    );
    assert_eq!(
        code_of(f.restore("x2", "snap", "a").await.map(|_| ())),
        Code::AlreadyExists
    );
    assert_eq!(
        code_of(f.restore("x3", "snap", "web").await.map(|_| ())),
        Code::AlreadyExists
    );
}

#[tokio::test]
async fn a_failed_restore_registers_nothing_and_releases_its_name() {
    let f = fixture(&[], 2);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    *f.probe.restore_failure.lock().unwrap() = Some(false);
    assert_eq!(
        code_of(f.restore("x1", "snap", "a").await.map(|_| ())),
        Code::Internal
    );
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    // A slot is free again, and the same name and request id work.
    f.restore("x1", "snap", "a").await.unwrap();
    assert_eq!(f.probe.restores.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_restore_respects_max_machines() {
    let f = fixture(&[], 1);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    assert_eq!(
        code_of(f.restore("x1", "snap", "").await.map(|_| ())),
        Code::ResourceExhausted
    );
    assert_eq!(f.probe.restores.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_restore_reports_whether_the_clock_was_confirmed() {
    let f = fixture(&[], 8);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "snap").await.unwrap();
    let ok = f.restore("x1", "snap", "").await.unwrap();
    assert!(ok.clock_refreshed);
    assert!(
        f.probe
            .commands
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("date -u -s @"))
    );
    f.probe.clock_skew.store(60, Ordering::SeqCst);
    assert!(!f.restore("x2", "snap", "").await.unwrap().clock_refreshed);
    f.probe.clock_skew.store(0, Ordering::SeqCst);
    *f.probe.failing.lock().unwrap() = Some("date -u");
    let failed = f.restore("x3", "snap", "").await.unwrap();
    assert!(!failed.clock_refreshed);
    assert_eq!(failed.machine.unwrap().state, MachineState::Running as i32);
    // A replay keeps the original outcome.
    assert!(f.restore("x1", "snap", "").await.unwrap().clock_refreshed);
}

#[tokio::test]
async fn a_second_host_on_the_same_store_keeps_its_own_private_scratch_and_touches_nothing_of_the_first()
 {
    let f = fixture(&[], 1);
    // Files of the first host, live, and a flat directory of a host from before sessions.
    let live = f.scratch().join("snapshots/live");
    fs::create_dir_all(&live).unwrap();
    fs::write(live.join("memory.img"), b"secret").unwrap();
    fs::create_dir_all(f.scratch().join("captures")).unwrap();
    fs::write(f.scratch().join("captures/1-0.frozen"), b"x").unwrap();
    fs::create_dir_all(f.store.join("run/old")).unwrap();
    let runtime = FakeRuntime(f.probe.clone(), f.store.clone());
    let second = Service::new(
        Box::new(runtime),
        SystemDiskStore::open(&f.store).unwrap(),
        VolumeStore::open(&f.store).unwrap(),
        ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap(),
        vec![],
        1,
        Duration::from_secs(3600),
    )
    .unwrap();
    let theirs = second.inner.as_ref().unwrap().scratch.clone();
    assert_ne!(theirs, f.scratch());
    assert_eq!(fs::read(live.join("memory.img")).unwrap(), b"secret");
    assert!(f.scratch().join("captures/1-0.frozen").is_file());
    assert!(f.store.join("run/old").is_dir());
    assert_eq!(fs::read_dir(theirs.join("snapshots")).unwrap().count(), 0);
    assert_eq!(crate::test_support::mode(theirs.join("snapshots")), 0o700);
    assert!(f.store.join("disks/base.qcow2").is_file());
    // A host that is gone takes its scratch with it; the first is still there.
    drop(second);
    assert!(!theirs.exists() && live.is_dir());
}

#[test]
fn a_runtime_session_must_be_an_absolute_existing_directory() {
    use crate::system_disks::session_from;
    assert!(session_from(None).unwrap().is_none());
    let dir = tempfile::tempdir().unwrap();
    let ok = session_from(Some(dir.path().into())).unwrap().unwrap();
    assert_eq!(ok, nestlet_vmm::sys::canonicalize(dir.path()).unwrap());
    for bad in ["", "relative/dir", "/nonexistent-nestlet-session"] {
        assert!(session_from(Some(bad.into())).is_err(), "{bad:?}");
    }
    let file = dir.path().join("file");
    fs::write(&file, b"").unwrap();
    assert!(session_from(Some(file.into())).is_err());
    assert!(session_from(Some(dir.path().join("..").join("x").into())).is_err());
}

/// A read-write mount owned by the default guest owner, as the host reports it.
fn mount(volume: &str, path: &str) -> wire::Mount {
    wire::Mount {
        volume: volume.into(),
        volume_id: String::new(),
        path: path.into(),
        read_only: Some(false),
        guest_uid: Some(0),
        guest_gid: Some(0),
    }
}

impl Fixture {
    /// A volume over `path`, or a managed directory without one.
    async fn create_volume(&self, name: &str, path: Option<&str>) -> Result<wire::Volume, Status> {
        MachinesService::create_volume(
            &self.service,
            Request::new(wire::CreateVolumeRequest {
                name: name.into(),
                path: path.map(Into::into),
            }),
        )
        .await
        .map(Response::into_inner)
    }

    async fn volume(&self, name: &str) -> Result<wire::Volume, Status> {
        MachinesService::get_volume(&self.service, Request::new(volume_key(name, "")))
            .await
            .map(Response::into_inner)
    }

    /// Whether the volume is unmounted; polled for the reason given at `tap_closed`.
    async fn unmounted(&self, name: &str) -> bool {
        for _ in 0..200 {
            if !self.volume(name).await.unwrap().mounted {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        false
    }

    async fn remove_volume(&self, name: &str) -> Result<wire::Volume, Status> {
        MachinesService::delete_volume(&self.service, Request::new(volume_key(name, "")))
            .await
            .map(Response::into_inner)
    }

    async fn start_mounting(
        &self,
        request_id: &str,
        mounts: &[(&str, &str)],
    ) -> Result<wire::Machine, Status> {
        self.start_mounts(
            request_id,
            mounts
                .iter()
                .map(|(volume, path)| mount(volume, path))
                .collect(),
        )
        .await
    }

    async fn start_mounts(
        &self,
        request_id: &str,
        mounts: Vec<wire::Mount>,
    ) -> Result<wire::Machine, Status> {
        self.start_with(wire::CreateMachineRequest {
            request_id: request_id.into(),
            mounts,
            ..request()
        })
        .await
    }
}

#[tokio::test]
async fn volumes_register_a_supplied_directory_or_create_a_managed_one_and_removal_keeps_both() {
    let f = fixture(&[], 1);
    let managed = f.create_volume("managed", None).await.unwrap();
    assert!(!managed.mounted);
    assert!(Path::new(&managed.path).is_absolute());
    assert!(Path::new(&managed.path).is_dir());
    assert_eq!(fs::read_dir(&managed.path).unwrap().count(), 0);
    assert_eq!(f.volume("managed").await.unwrap(), managed);

    let external = f._dir.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("keep"), b"mine").unwrap();
    let supplied = f
        .create_volume("supplied", Some(external.to_str().unwrap()))
        .await
        .unwrap();
    assert_eq!(Path::new(&supplied.path), external);
    assert_eq!(f.volume("supplied").await.unwrap().path, supplied.path);
    assert_eq!(fs::read(external.join("keep")).unwrap(), b"mine");

    // Removal reports the registration it ended and touches neither directory.
    fs::write(Path::new(&managed.path).join("data"), b"kept").unwrap();
    for removed in [&managed, &supplied] {
        let reply = f.remove_volume(&removed.name).await.unwrap();
        assert_eq!(
            (reply.id, reply.path),
            (removed.id.clone(), removed.path.clone())
        );
        assert_eq!(
            f.volume(&removed.name).await.unwrap_err().code(),
            Code::NotFound
        );
    }
    assert_eq!(fs::read(external.join("keep")).unwrap(), b"mine");
    assert_eq!(
        fs::read(Path::new(&managed.path).join("data")).unwrap(),
        b"kept"
    );

    // The name is free again, and is a new volume over a new directory.
    let again = f.create_volume("managed", None).await.unwrap();
    assert_ne!(again.id, managed.id);
    assert_ne!(again.path, managed.path);
    assert_eq!(fs::read_dir(&again.path).unwrap().count(), 0);
    assert!(Path::new(&managed.path).is_dir());
}

#[tokio::test]
async fn volume_creation_reports_duplicates_and_bad_input_and_the_host_offers_volumes() {
    let f = fixture(&[], 1);
    let first = f.create_volume("data", None).await.unwrap();
    let external = f._dir.path().join("other");
    fs::create_dir(&external).unwrap();
    for path in [None, Some(external.to_str().unwrap())] {
        assert_eq!(
            f.create_volume("data", path).await.unwrap_err().code(),
            Code::AlreadyExists
        );
    }
    assert_eq!(f.volume("data").await.unwrap(), first);
    assert_eq!(
        f.create_volume(".x", None).await.unwrap_err().code(),
        Code::InvalidArgument
    );
    let file = f._dir.path().join("file");
    fs::write(&file, b"x").unwrap();
    let missing = f._dir.path().join("missing");
    for (path, code) in [
        ("", Code::InvalidArgument),
        ("relative/dir", Code::InvalidArgument),
        ("/a/../b", Code::InvalidArgument),
        (file.to_str().unwrap(), Code::InvalidArgument),
        (missing.to_str().unwrap(), Code::NotFound),
    ] {
        let error = f.create_volume("bad", Some(path)).await.unwrap_err();
        assert_eq!(error.code(), code, "{path:?}");
        assert_eq!(
            f.volume("bad").await.unwrap_err().code(),
            Code::NotFound,
            "{path:?}"
        );
    }
    let negotiated = MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(negotiated.volumes);
}

#[tokio::test]
async fn machines_share_a_volume_and_its_removal_waits_for_the_last_of_them() {
    let f = fixture(&[], 4);
    let created = f.create_volume("data", None).await.unwrap();
    assert!(!created.mounted);
    let a = f.start_mounting("a", &[("data", "/data")]).await.unwrap();
    assert_eq!(a.mounts, [mount("data", "/data")]);
    assert!(f.volume("data").await.unwrap().mounted);
    // A second machine mounts it at once; only the removal is refused, naming the volume.
    let b = f.start_mounting("b", &[("data", "/mnt")]).await.unwrap();
    assert_eq!(b.mounts, [mount("data", "/mnt")]);
    let refused = f.remove_volume("data").await.unwrap_err();
    assert_eq!(refused.code(), Code::FailedPrecondition);
    assert_eq!(refused.message(), "volume in use: data");
    assert_reason(&refused, "volume_in_use", &[("volume", "data")]);
    assert_eq!(f.state(&a.machine_id).await, MachineState::Running as i32);
    assert_eq!(f.state(&b.machine_id).await, MachineState::Running as i32);

    assert!(f.stop(&a.machine_id).await.unwrap().mounts.is_empty());
    assert!(f.volume("data").await.unwrap().mounted, "b still has it");
    assert_eq!(
        f.remove_volume("data").await.unwrap_err().message(),
        "volume in use: data"
    );
    f.stop(&b.machine_id).await.unwrap();
    assert!(f.unmounted("data").await);
    // A stopped machine still exists, and a new one mounts the volume.
    let c = f.start_mounting("c", &[("data", "/srv")]).await.unwrap();
    assert_eq!(c.mounts.len(), 1);
    f.destroy(&c.machine_id).await.unwrap();
    assert!(f.unmounted("data").await);
    let removed = f.remove_volume("data").await.unwrap();
    assert!(
        Path::new(&removed.path).is_dir(),
        "removal kept the directory"
    );
}

#[tokio::test]
async fn a_mount_states_its_access_and_the_selected_guest_owner_is_reported() {
    let f = fixture(&[], 4);
    f.create_volume("a", None).await.unwrap();
    f.create_volume("b", None).await.unwrap();
    let read_only = wire::Mount {
        read_only: Some(true),
        guest_uid: Some(1001),
        guest_gid: Some(1002),
        ..mount("a", "/ro")
    };
    let machine = f
        .start_mounts("owners", vec![read_only.clone(), mount("b", "/rw")])
        .await
        .unwrap();
    assert_eq!(machine.mounts, [read_only, mount("b", "/rw")]);
    // Whether a mount is read-only must be stated: absence is not read-write.
    let unstated = wire::Mount {
        read_only: None,
        ..mount("a", "/other")
    };
    let error = f
        .start_mounts("unstated", vec![unstated])
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn destroying_a_machine_releases_its_volumes_and_removal_then_succeeds() {
    let f = fixture(&[], 2);
    f.create_volume("data", None).await.unwrap();
    let a = f.start_mounting("a", &[("data", "/data")]).await.unwrap();
    f.destroy(&a.machine_id).await.unwrap();
    assert!(f.unmounted("data").await);
    assert_eq!(f.remove_volume("data").await.unwrap().name, "data");
    assert_eq!(f.volume("data").await.unwrap_err().code(), Code::NotFound);
    assert_eq!(
        f.start_mounting("b", &[("data", "/data")])
            .await
            .unwrap_err()
            .code(),
        Code::NotFound
    );
}

#[tokio::test]
async fn a_failed_boot_or_mount_set_releases_every_volume() {
    let f = fixture(&[], 2);
    f.create_volume("one", None).await.unwrap();
    f.create_volume("two", None).await.unwrap();
    // The second volume is missing: the first lease taken is dropped again.
    let missing = f
        .start_mounting("a", &[("one", "/one"), ("absent", "/absent")])
        .await;
    assert_eq!(missing.unwrap_err().code(), Code::NotFound);
    assert!(f.unmounted("one").await);
    // The boot itself fails.
    *f.probe.boot_failure.lock().unwrap() = Some(false);
    let failed = f
        .start_mounting("b", &[("one", "/one"), ("two", "/two")])
        .await;
    assert_eq!(failed.unwrap_err().code(), Code::Internal);
    for name in ["one", "two"] {
        assert!(f.unmounted(name).await, "{name} stayed locked");
    }
    // A boot whose cleanup fails keeps its machine, and the volumes with it.
    *f.probe.boot_failure.lock().unwrap() = Some(true);
    assert!(f.start_mounting("c", &[("one", "/one")]).await.is_err());
    assert!(f.volume("one").await.unwrap().mounted);
    assert_eq!(
        f.remove_volume("one").await.unwrap_err().message(),
        "volume in use: one"
    );
}

#[tokio::test]
async fn mount_lists_are_validated_before_anything_is_reserved() {
    let f = fixture(&[], 2);
    f.create_volume("a", None).await.unwrap();
    f.create_volume("b", None).await.unwrap();
    let bad: [&[(&str, &str)]; 5] = [
        &[("a", "data")],
        &[("a", "/data/../x")],
        &[("a", "/data"), ("b", "/data")],
        &[("a", "/data"), ("b", "/data/sub")],
        &[("a", "/")],
    ];
    for (n, mounts) in bad.iter().enumerate() {
        let error = f
            .start_mounting(&format!("bad{n}"), mounts)
            .await
            .unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{mounts:?}");
    }
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
    // Nothing was reserved: both slots are free.
    f.start("ok1", "").await.unwrap();
    f.start("ok2", "").await.unwrap();
}

#[tokio::test]
async fn a_checkpoint_of_a_machine_with_mounts_needs_an_explicit_volume_mode() {
    let f = fixture(&[], 4);
    f.create_volume("data", None).await.unwrap();
    let a = f.start_mounting("a", &[("data", "/data")]).await.unwrap();
    let fork = f.fork("f1", &a.machine_id, "child").await.unwrap_err();
    let snapshot = f.snapshot("s1", &a.machine_id, "snap").await.unwrap_err();
    for error in [fork, snapshot] {
        assert_eq!(error.code(), Code::InvalidArgument);
    }
    // Nothing was captured or created, and the machine keeps running with its volume.
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 0);
    assert_eq!(f.views(), 0);
    assert_eq!(f.state(&a.machine_id).await, MachineState::Running as i32);
    assert!(f.volume("data").await.unwrap().mounted);
    assert_eq!(f.start("plain", "").await.unwrap().mounts.len(), 0);
}

#[tokio::test]
async fn shared_and_copy_checkpoints_keep_the_mounts_and_their_access_modes() {
    let f = fixture(&[], 4);
    f.create_volume("data", None).await.unwrap();
    let source = wire::Mount {
        read_only: Some(true),
        guest_uid: Some(1001),
        guest_gid: Some(1001),
        ..mount("data", "/data")
    };
    let a = f.start_mounts("a", vec![source.clone()]).await.unwrap();
    for (n, mode) in [
        wire::VolumeCheckpointMode::Shared,
        wire::VolumeCheckpointMode::Copy,
    ]
    .into_iter()
    .enumerate()
    {
        f.snapshot_mode(&format!("s{n}"), &a.machine_id, &format!("snap{n}"), mode)
            .await
            .unwrap();
        let child = f
            .fork_with(wire::ForkMachineRequest {
                request_id: format!("f{n}"),
                source: a.machine_id.clone(),
                volume_mode: mode as i32,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(child.mounts.len(), 1, "{mode:?}");
        assert_eq!(child.mounts[0].read_only, Some(true), "{mode:?}");
        assert_eq!(child.mounts[0].guest_uid, Some(1001), "{mode:?}");
    }
    assert_eq!(f.state(&a.machine_id).await, MachineState::Running as i32);
}

impl Fixture {
    /// The directories served to the boots of `kind`, one list per boot, oldest first.
    fn served(&self, kind: &str) -> Vec<Vec<DirectoryMount>> {
        self.probe
            .directories
            .lock()
            .unwrap()
            .iter()
            .filter(|(boot, _)| *boot == kind)
            .map(|(_, directories)| directories.clone())
            .collect()
    }

    async fn delete_snapshot(&self, name: &str) -> Result<wire::Snapshot, Status> {
        MachinesService::delete_snapshot(
            &self.service,
            Request::new(wire::DeleteSnapshotRequest {
                name: name.into(),
                id: String::new(),
            }),
        )
        .await
        .map(Response::into_inner)
    }
}

#[tokio::test]
async fn the_directories_a_machine_mounts_reach_the_runtime_with_their_access_and_owner() {
    let f = fixture(&[], 4);
    let data = f.create_volume("data", None).await.unwrap();
    let read_only = wire::Mount {
        read_only: Some(true),
        guest_uid: Some(1001),
        guest_gid: None,
        ..mount("data", "/data")
    };
    let machine = f.start_mounts("a", vec![read_only]).await.unwrap();
    // The host reports the default group it applies.
    assert_eq!(machine.mounts[0].guest_gid, Some(0));
    let served = f.served("boot");
    let [directory] = served[0].as_slice() else {
        panic!("one directory: {served:?}");
    };
    assert_eq!(directory.source, Path::new(&data.path));
    assert_eq!(directory.guest_path, "/data");
    assert!(directory.read_only);
    assert_eq!((directory.guest_uid, directory.guest_gid), (1001, 0));
    // The daemons end with the VM: the registration is only locked while it lives.
    f.stop(&machine.machine_id).await.unwrap();
    assert!(f.unmounted("data").await);
}

#[tokio::test]
async fn a_host_that_cannot_serve_directories_refuses_the_mount_without_taking_the_volume() {
    let f = fixture(&[], 2);
    f.create_volume("data", None).await.unwrap();
    f.probe.no_directories.store(true, Ordering::SeqCst);
    let error = f
        .start_mounting("a", &[("data", "/data")])
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(error.message().contains("directory mounts"), "{error}");
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
    assert!(!f.volume("data").await.unwrap().mounted);
    // A machine without mounts is not affected.
    f.start("plain", "").await.unwrap();
}

#[tokio::test]
async fn an_image_machine_mounts_directories() {
    let f = fixture(&[], 2);
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let (bytes, _) = crate::images::tests::archive(
        &[crate::images::tests::rootfs()],
        crate::images::tests::CREATED,
    );
    let file = f._dir.path().join("app.tar");
    fs::write(&file, bytes).unwrap();
    catalog
        .load(&file, Some("app"), Actor::Unrestricted)
        .unwrap();
    let data = f.create_volume("data", None).await.unwrap();
    let machine = f
        .start_with(wire::CreateMachineRequest {
            request_id: "img".into(),
            disk_id: String::new(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: "app".into(),
            }),
            mounts: vec![mount("data", "/data")],
            ..request()
        })
        .await
        .unwrap();
    assert_eq!(machine.mounts, [mount("data", "/data")]);
    let served = f.served("image");
    assert_eq!(served[0][0].source, Path::new(&data.path));
    assert!(f.volume("data").await.unwrap().mounted);
    // A host that cannot serve directories refuses an image's mount too.
    f.probe.no_directories.store(true, Ordering::SeqCst);
    let refused = f
        .start_with(wire::CreateMachineRequest {
            request_id: "img2".into(),
            disk_id: String::new(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: "app".into(),
            }),
            mounts: vec![mount("data", "/data")],
            ..request()
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code(), Code::FailedPrecondition);
}

#[tokio::test]
async fn a_shared_snapshot_keeps_the_live_directory_registered_and_restores_onto_it() {
    let f = fixture(&[], 4);
    let data = f.create_volume("data", None).await.unwrap();
    let a = f.start_mounting("a", &[("data", "/data")]).await.unwrap();
    f.snapshot_mode(
        "s",
        &a.machine_id,
        "snap",
        wire::VolumeCheckpointMode::Shared,
    )
    .await
    .unwrap();
    f.destroy(&a.machine_id).await.unwrap();
    // Only the snapshot depends on the registration now.
    assert_eq!(
        f.remove_volume("data").await.unwrap_err().message(),
        "volume in use: data"
    );
    fs::write(Path::new(&data.path).join("later"), b"x").unwrap();
    let restored = f
        .restore("r", "snap", "back")
        .await
        .unwrap()
        .machine
        .unwrap();
    assert_eq!(restored.mounts, [mount("data", "/data")]);
    let served = f.served("restore");
    assert_eq!(served[0][0].source, Path::new(&data.path));
    assert!(Path::new(&data.path).join("later").is_file(), "no rollback");
    f.destroy(&restored.machine_id).await.unwrap();
    f.delete_snapshot("snap").await.unwrap();
    assert_eq!(f.remove_volume("data").await.unwrap().name, "data");
    assert!(Path::new(&data.path).is_dir(), "the directory is kept");
}

#[tokio::test]
async fn each_restore_of_a_copy_snapshot_gets_its_own_copy_and_the_source_is_untouched() {
    let f = fixture(&[], 6);
    let data = f.create_volume("data", None).await.unwrap();
    let live = Path::new(&data.path);
    fs::write(live.join("seed"), b"one").unwrap();
    let a = f.start_mounting("a", &[("data", "/data")]).await.unwrap();
    f.snapshot_mode("s", &a.machine_id, "snap", wire::VolumeCheckpointMode::Copy)
        .await
        .unwrap();
    // Later writes to the live directory do not reach the snapshot.
    fs::write(live.join("seed"), b"two").unwrap();
    let first = f
        .restore("r1", "snap", "one")
        .await
        .unwrap()
        .machine
        .unwrap();
    let second = f
        .restore("r2", "snap", "two")
        .await
        .unwrap()
        .machine
        .unwrap();
    assert_eq!(first.mounts, a.mounts);
    let served = f.served("restore");
    let (one, two) = (&served[0][0].source, &served[1][0].source);
    assert_ne!(one, two);
    for copy in [one, two] {
        assert_ne!(copy.as_path(), live);
        assert_eq!(fs::read(copy.join("seed")).unwrap(), b"one");
    }
    fs::write(one.join("seed"), b"changed").unwrap();
    fs::write(one.join("new"), b"x").unwrap();
    assert_eq!(fs::read(two.join("seed")).unwrap(), b"one");
    assert!(!two.join("new").exists());
    assert_eq!(fs::read(live.join("seed")).unwrap(), b"two");
    assert!(!live.join("new").exists());
    // Copies depend on nothing registered: the volume can go while the snapshot lives.
    f.destroy(&a.machine_id).await.unwrap();
    assert_eq!(f.remove_volume("data").await.unwrap().name, "data");
    // A restore's copy goes with its machine; the live directory never does.
    f.destroy(&first.machine_id).await.unwrap();
    assert!(!one.exists());
    assert!(two.exists());
    f.destroy(&second.machine_id).await.unwrap();
    assert!(!two.exists());
    // The baseline stays for more restores until the snapshot is deleted.
    let third = f
        .restore("r3", "snap", "three")
        .await
        .unwrap()
        .machine
        .unwrap();
    assert_eq!(
        fs::read(f.served("restore")[2][0].source.join("seed")).unwrap(),
        b"one"
    );
    f.destroy(&third.machine_id).await.unwrap();
    f.delete_snapshot("snap").await.unwrap();
    assert!(live.join("seed").is_file());
}

#[tokio::test]
async fn fork_children_in_copy_mode_each_get_independent_data_and_a_failed_copy_publishes_nothing()
{
    let f = fixture(&[], 6);
    let data = f.create_volume("data", None).await.unwrap();
    let live = Path::new(&data.path);
    fs::write(live.join("seed"), b"one").unwrap();
    let a = f.start_mounting("a", &[("data", "/data")]).await.unwrap();
    let fork = |id: &str, mode: wire::VolumeCheckpointMode| {
        f.fork_with(wire::ForkMachineRequest {
            request_id: id.into(),
            source: a.machine_id.clone(),
            volume_mode: mode as i32,
            ..Default::default()
        })
    };
    // A copy that fails creates no child and freezes nothing.
    f.probe.copy_directory_fails.store(true, Ordering::SeqCst);
    assert_eq!(
        fork("bad", wire::VolumeCheckpointMode::Copy)
            .await
            .unwrap_err()
            .code(),
        Code::Internal
    );
    assert_eq!(f.probe.captures.load(Ordering::SeqCst), 0);
    f.probe.copy_directory_fails.store(false, Ordering::SeqCst);
    let c1 = fork("f1", wire::VolumeCheckpointMode::Copy).await.unwrap();
    let c2 = fork("f2", wire::VolumeCheckpointMode::Copy).await.unwrap();
    let served = f.served("view");
    // Each child boots twice from its view, always on the same directory.
    let [(a1, a2), (b1, b2)] = [(&served[0], &served[1]), (&served[2], &served[3])];
    assert_eq!(a1[0].source, a2[0].source);
    assert_eq!(b1[0].source, b2[0].source);
    assert_ne!(a1[0].source, b1[0].source);
    for directory in [&a1[0], &b1[0]] {
        assert_ne!(directory.source, live);
        assert_eq!(fs::read(directory.source.join("seed")).unwrap(), b"one");
    }
    fs::write(a1[0].source.join("seed"), b"child").unwrap();
    assert_eq!(fs::read(b1[0].source.join("seed")).unwrap(), b"one");
    assert_eq!(fs::read(live.join("seed")).unwrap(), b"one");
    // A shared fork refers to the live directory itself.
    let shared = fork("f3", wire::VolumeCheckpointMode::Shared)
        .await
        .unwrap();
    assert_eq!(f.served("view")[4][0].source, live);
    for child in [&c1, &c2, &shared] {
        f.destroy(&child.machine_id).await.unwrap();
    }
    assert!(!a1[0].source.exists());
    assert!(!b1[0].source.exists());
    assert!(live.join("seed").is_file());
}

#[tokio::test]
async fn a_machine_boots_a_local_image_and_pins_it() {
    let f = fixture(&["br0"], 4);
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let (bytes, digest) = crate::images::tests::archive(
        &[crate::images::tests::rootfs()],
        crate::images::tests::CREATED,
    );
    let file = f._dir.path().join("app.tar");
    fs::write(&file, bytes).unwrap();
    catalog
        .load(&file, Some("app"), Actor::Unrestricted)
        .unwrap();
    let image = |reference: &str| wire::ImageRef {
        host_id: String::new(),
        reference: reference.into(),
    };
    let started = |request_id: &str, reference: &str| {
        f.start_with(wire::CreateMachineRequest {
            request_id: request_id.into(),
            disk_id: String::new(),
            image: Some(image(reference)),
            ..request()
        })
    };
    // A tag and the digest select the same content, which stays pinned while it runs.
    let machine = started("r1", "app").await.unwrap();
    assert_eq!(machine.image_digest, digest);
    assert!(machine.disk_id.is_empty());
    assert_eq!(f.probe.image_boots.lock().unwrap()[0].1.cpus, 2);
    let second = started("r2", &digest).await.unwrap();
    assert_eq!(second.image_digest, digest);
    let error = catalog.remove(&digest, Actor::Unrestricted).unwrap_err();
    assert_eq!(error.to_string(), format!("image in use: {digest}"));
    assert_reason(
        &reason::from_io(Code::FailedPrecondition, &error),
        "image_in_use",
        &[("image", &digest)],
    );
    // Neither a disk and an image together nor neither, and nothing unknown, boots.
    for (disk, reference, code) in [
        ("base", Some("app"), tonic::Code::InvalidArgument),
        ("", None, tonic::Code::InvalidArgument),
        ("", Some("absent"), tonic::Code::NotFound),
    ] {
        let error = f
            .start_with(wire::CreateMachineRequest {
                request_id: "bad".into(),
                disk_id: disk.into(),
                image: reference.map(image),
                ..request()
            })
            .await
            .unwrap_err();
        assert_eq!(error.code(), code, "{disk:?} {reference:?}");
    }
    // An image machine has no bridge network, seal or memory snapshot.
    let error = f
        .start_with(wire::CreateMachineRequest {
            request_id: "net".into(),
            disk_id: String::new(),
            image: Some(image("app")),
            network: Some(dhcp("br0")),
            ..request()
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::FailedPrecondition);
    for error in [
        MachinesService::seal_machine(
            &f.service,
            Request::new(wire::SealMachineRequest {
                machine_id: machine.machine_id.clone(),
                disk_id: "new".into(),
                timeout_ms: 0,
                request_id: "seal-image".into(),
            }),
        )
        .await
        .map(|_| ())
        .unwrap_err(),
        f.fork_with(wire::ForkMachineRequest {
            request_id: "f".into(),
            source: machine.machine_id.clone(),
            network: Some(dhcp("br0")),
            ..Default::default()
        })
        .await
        .map(|_| ())
        .unwrap_err(),
    ] {
        assert_eq!(error.code(), tonic::Code::FailedPrecondition, "{error}");
        assert_eq!(reason_of(&error), "unsupported_for_image_machines");
        assert!(
            error
                .message()
                .starts_with("unsupported for image machines"),
            "{error}"
        );
    }
    // The pin is held until the last machine is destroyed.
    MachinesService::delete_machine(&f.service, Request::new(machine_ref(&machine.machine_id)))
        .await
        .unwrap();
    assert!(catalog.remove(&digest, Actor::Unrestricted).is_err());
    MachinesService::delete_machine(&f.service, Request::new(machine_ref(&second.machine_id)))
        .await
        .unwrap();
    catalog.remove(&digest, Actor::Unrestricted).unwrap();
}

#[tokio::test]
async fn a_disk_snapshot_of_an_image_machine_starts_machines_without_the_image() {
    let f = fixture(&[], 8);
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let (bytes, digest) = crate::images::tests::archive(
        &[crate::images::tests::rootfs()],
        crate::images::tests::CREATED,
    );
    let file = f._dir.path().join("app.tar");
    fs::write(&file, bytes).unwrap();
    catalog
        .load(&file, Some("app"), Actor::Unrestricted)
        .unwrap();
    let web = f
        .start_with(wire::CreateMachineRequest {
            request_id: "r1".into(),
            name: "web".into(),
            disk_id: String::new(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: "app".into(),
            }),
            ..request()
        })
        .await
        .unwrap();
    let taken = f.disk_snapshot("s1", "web", "ready").await.unwrap();
    assert_eq!((taken.contains_memory, taken.disk_id.as_str()), (false, ""));
    assert_eq!(taken.image_digest, digest);
    assert!(!taken.image_reference.is_empty());
    assert_eq!((taken.cpus, taken.memory_mib), (2, 512));
    // A fork runs the same image on a disk of its own.
    let child = f.fork("f1", "web", "child").await.unwrap();
    assert_eq!(child.image_digest, digest);
    // The source, its image and even the snapshot can go, and what was started stays.
    let first = f.start_from("r2", "ready").await.unwrap();
    assert_eq!(first.image_digest, digest);
    for machine in [&web.machine_id, &child.machine_id, &first.machine_id] {
        f.destroy(machine).await.unwrap();
    }
    catalog.remove(&digest, Actor::Unrestricted).unwrap();
    let second = f.start_from("r3", "ready").await.unwrap();
    assert_eq!(second.image_digest, digest);
    let (disk, shape) = f.probe.image_boots.lock().unwrap().last().unwrap().clone();
    assert_eq!((shape.cpus, shape.memory_mib), (2, 512));
    assert_eq!(fs::read(&disk).unwrap(), b"overlay");
    f.remove_snapshot("ready").await.unwrap();
    assert!(disk.is_file());
    // The replay of a start does not need the snapshot any more.
    let replay = f.start_from("r3", "ready").await.unwrap();
    assert_eq!(replay.machine_id, second.machine_id);
    assert_eq!(code_of(f.start_from("r4", "ready").await), Code::NotFound);
    f.destroy(&second.machine_id).await.unwrap();
    assert!(!disk.exists());
}

#[tokio::test]
async fn both_kinds_of_snapshot_share_names_and_lists_but_not_uses() {
    let f = fixture(&[], 8);
    f.start("r1", "web").await.unwrap();
    f.snapshot("s1", "web", "memory").await.unwrap();
    let disk = f.disk_snapshot("s2", "web", "disk").await.unwrap();
    assert_eq!(disk.disk_id, "base");
    assert!(disk.size_bytes > 0);
    for (request_id, of_disk, name) in [("s3", true, "memory"), ("s4", false, "disk")] {
        let taken = if of_disk {
            f.disk_snapshot(request_id, "web", name).await
        } else {
            f.snapshot(request_id, "web", name).await
        };
        assert_eq!(code_of(taken), Code::AlreadyExists, "{name}");
    }
    let page = |page_token: String| {
        f.service.op_list_snapshots(
            me(),
            wire::ListSnapshotsRequest {
                page_size: 1,
                page_token,
            },
        )
    };
    let first = page(String::new()).await.unwrap().into_inner();
    let second = page(first.next_page_token).await.unwrap().into_inner();
    assert_eq!(second.next_page_token, "");
    let mut names: Vec<_> = first
        .snapshots
        .iter()
        .chain(&second.snapshots)
        .map(|snapshot| (snapshot.name.as_str(), snapshot.contains_memory))
        .collect();
    names.sort();
    assert_eq!(names, [("disk", false), ("memory", true)]);
    // Each kind names the call that starts it.
    let error = f.restore("x1", "disk", "").await.unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(error.message().contains("start a machine"), "{error}");
    let error = f.start_from("r2", "memory").await.unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(error.message().contains("restore"), "{error}");
    // A system disk is booted twice, the first time to reset its identity.
    let boots = f.probe.boots.load(Ordering::SeqCst);
    let started = f.start_from("r3", "disk").await.unwrap();
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), boots + 2);
    assert_eq!(started.disk_id, "");
    // What was started can be snapshotted, forked and saved with its memory.
    f.disk_snapshot("s5", &started.machine_id, "again")
        .await
        .unwrap();
    f.snapshot("s6", &started.machine_id, "again-memory")
        .await
        .unwrap();
    f.fork("f1", &started.machine_id, "child").await.unwrap();
    f.destroy(&started.machine_id).await.unwrap();
    f.restore("x2", "again-memory", "").await.unwrap();
}

#[tokio::test]
async fn a_snapshot_handle_reaches_another_processes_disk_snapshot_of_the_same_name() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    let own = f.snapshot("s1", "web", "ready").await.unwrap();
    let inner = f.service.inner.as_ref().unwrap();
    let reserved = inner
        .disk_snapshots
        .reserve(crate::disk_snapshots::DiskSnapshot {
            id: "other".into(),
            owner: me().0,
            name: "ready".into(),
            source_machine_id: "m".into(),
            disk_id: "base".into(),
            image_digest: String::new(),
            image_reference: String::new(),
            cpus: 1,
            memory_mib: 512,
            bytes: 0,
            created_unix_ms: 0,
        })
        .unwrap();
    fs::write(reserved.dir().join(crate::disk_snapshots::DISK), "disk").unwrap();
    reserved.commit().unwrap();
    let id_of = |id: &str| {
        inner
            .find_snapshot(me(), "ready", id)
            .map(|found| found.wire().id)
    };
    assert_eq!(id_of("").unwrap(), own.id);
    assert_eq!(id_of(&own.id).unwrap(), own.id);
    assert_eq!(id_of("other").unwrap(), "other");
    assert_eq!(id_of("gone").unwrap_err().code(), Code::NotFound);
}

#[tokio::test]
async fn a_disk_snapshot_replays_and_frees_its_name_when_it_fails() {
    let f = fixture(&[], 4);
    f.start("r1", "web").await.unwrap();
    *f.probe.failing.lock().unwrap() = Some("sync");
    f.disk_snapshot("s1", "web", "ready").await.unwrap_err();
    *f.probe.failing.lock().unwrap() = None;
    let taken = f.disk_snapshot("s1", "web", "ready").await.unwrap();
    assert_eq!(f.disk_snapshot("s1", "web", "ready").await.unwrap(), taken);
    assert_eq!(
        code_of(f.disk_snapshot("s1", "web", "other").await),
        Code::AlreadyExists
    );
    f.remove_snapshot("ready").await.unwrap();
    assert_eq!(
        code_of(f.disk_snapshot("s1", "web", "ready").await),
        Code::FailedPrecondition
    );
    let mode = wire::CreateSnapshotRequest {
        request_id: "s2".into(),
        source: "web".into(),
        name: "ready".into(),
        kind: wire::SnapshotKind::Disk as i32,
        volume_mode: wire::VolumeCheckpointMode::Copy as i32,
        ..Default::default()
    };
    assert_eq!(
        code_of(f.service.op_create_snapshot(me(), mode).await),
        Code::InvalidArgument
    );
}

#[tokio::test]
async fn metrics_are_private_and_uptime_follows_the_current_run() {
    let f = fixture(&[], 4);
    let machine = f.start("metrics-start", "metrics-box").await.unwrap();
    let metrics = |name: &str| {
        MachinesService::get_machine_metrics(
            &f.service,
            Request::new(wire::GetMachineMetricsRequest { name: name.into() }),
        )
    };
    let slot = f
        .service
        .inner()
        .unwrap()
        .slot(&machine.machine_id, me())
        .unwrap();
    slot.info.lock().unwrap().started = Some(Instant::now() - Duration::from_secs(30));
    let observed = metrics("metrics-box").await.unwrap().into_inner();
    assert!(observed.uptime_ms.unwrap() >= 30_000);
    assert_eq!(
        (
            observed.cpu_percent,
            observed.memory_used_bytes,
            observed.memory_total_bytes
        ),
        (None, None, None)
    );

    let denied = MachinesService::get_machine_metrics(
        &f.service,
        by(
            me().0.wrapping_add(1),
            wire::GetMachineMetricsRequest {
                name: machine.machine_id.clone(),
            },
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(denied.code(), Code::NotFound);

    slot.set(MachineState::Unspecified, String::new());
    let unknown = metrics(&machine.machine_id).await.unwrap().into_inner();
    assert_eq!(
        (
            unknown.uptime_ms,
            unknown.cpu_percent,
            unknown.memory_used_bytes,
            unknown.memory_total_bytes
        ),
        (None, None, None, None)
    );
    slot.set(MachineState::Running, String::new());

    f.snapshot("metrics-snapshot", &machine.machine_id, "metrics-snap")
        .await
        .unwrap();
    let restored = f
        .restore("metrics-restore", "metrics-snap", "metrics-copy")
        .await
        .unwrap();
    let restored = restored.machine.unwrap();
    assert!(
        metrics(&restored.machine_id)
            .await
            .unwrap()
            .into_inner()
            .uptime_ms
            .unwrap()
            < 30_000
    );

    f.stop(&machine.machine_id).await.unwrap();
    let stopped = metrics(&machine.machine_id).await.unwrap().into_inner();
    assert_eq!(
        (
            stopped.uptime_ms,
            stopped.cpu_percent,
            stopped.memory_used_bytes,
            stopped.memory_total_bytes
        ),
        (None, None, None, None)
    );

    MachinesService::restart_machine(
        &f.service,
        Request::new(wire::RestartMachineRequest {
            machine_id: machine.machine_id.clone(),
            start_timeout_ms: 0,
            request_id: "metrics-restart".into(),
        }),
    )
    .await
    .unwrap();
    assert!(
        metrics(&machine.machine_id)
            .await
            .unwrap()
            .into_inner()
            .uptime_ms
            .unwrap()
            < 30_000
    );
}

#[tokio::test]
async fn a_stopped_machine_restarts_from_its_retained_disks() {
    let f = fixture(&[], 4);
    let machine = f.start("r1", "web").await.unwrap();
    let attempts = AtomicUsize::new(0);
    let restart = |id: &str| {
        MachinesService::restart_machine(
            &f.service,
            Request::new(wire::RestartMachineRequest {
                machine_id: id.into(),
                start_timeout_ms: 0,
                request_id: format!("restart-{}", attempts.fetch_add(1, Ordering::SeqCst)),
            }),
        )
    };
    // Only a stopped machine restarts.
    let error = restart(&machine.machine_id).await.unwrap_err();
    assert_eq!(error.code(), tonic::Code::FailedPrecondition);
    f.stop(&machine.machine_id).await.unwrap();
    // A failed boot keeps the machine stopped and the disks, so another try works.
    f.probe.restart_fails.store(true, Ordering::SeqCst);
    assert_eq!(
        restart(&machine.machine_id).await.unwrap_err().code(),
        tonic::Code::Internal
    );
    let state =
        MachinesService::get_machine(&f.service, Request::new(machine_ref(&machine.machine_id)))
            .await
            .unwrap()
            .into_inner()
            .state;
    assert_eq!(state, wire::MachineState::Stopped as i32);
    f.probe.restart_fails.store(false, Ordering::SeqCst);
    let again = restart(&machine.machine_id).await.unwrap().into_inner();
    assert_eq!(again.machine_id, machine.machine_id);
    assert_eq!(again.name, "web");
    assert_eq!(again.state, wire::MachineState::Running as i32);
    assert_eq!(f.probe.restarts.load(Ordering::SeqCst), 1);
    assert_eq!(
        f.probe.boots.load(Ordering::SeqCst),
        1,
        "a restart is not a new boot"
    );
    // It can be stopped and restarted again, and runs commands.
    f.stop(&machine.machine_id).await.unwrap();
    restart(&machine.machine_id).await.unwrap();
    MachinesService::exec_machine_command(
        &f.service,
        Request::new(wire::ExecMachineCommandRequest {
            machine_id: machine.machine_id.clone(),
            ..argv(&["true"])
        }),
    )
    .await
    .unwrap();
    // A guest that cannot restart is refused up front; a destroyed machine cannot restart.
    f.stop(&machine.machine_id).await.unwrap();
    f.probe.unrestartable.store(true, Ordering::SeqCst);
    let refused = restart(&machine.machine_id).await.unwrap_err();
    assert_eq!(refused.code(), tonic::Code::FailedPrecondition);
    assert_eq!(reason_of(&refused), "restart_unsupported");
    MachinesService::delete_machine(&f.service, Request::new(machine_ref(&machine.machine_id)))
        .await
        .unwrap();
    assert_eq!(
        restart(&machine.machine_id).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
}

type Owner = <Service as MachinesService>::OwnMachineStream;

impl Fixture {
    async fn own(&self, id: &str) -> Owner {
        MachinesService::own_machine(&self.service, Request::new(machine_ref(id)))
            .await
            .unwrap()
            .into_inner()
    }

    /// Wait, then run the sweep the host runs on a timer.
    async fn sweep_after(&self, wait: Duration) {
        tokio::time::sleep(wait).await;
        self.service.expire();
    }
}

async fn next_state(owner: &mut Owner) -> Option<Result<i32, Status>> {
    use tokio_stream::StreamExt;
    owner.next().await.map(|item| item.map(|m| m.state))
}

#[tokio::test]
async fn a_machine_lives_while_its_owner_stream_is_open_and_is_reclaimed_when_it_ends() {
    let f = fixture_with_lease(&[], 4, Duration::from_millis(300));
    let kept = f.start("e1", "kept").await.unwrap();
    let running = f.start("e2", "running").await.unwrap();
    let stopped = f.start("e3", "stopped").await.unwrap();
    f.stop(&stopped.machine_id).await.unwrap();
    let mut kept_owner = f.own(&kept.machine_id).await;
    let mut running_owner = f.own(&running.machine_id).await;
    let stopped_owner = f.own(&stopped.machine_id).await;
    // The owner sees the machine at once, and again after each change.
    assert_eq!(
        next_state(&mut running_owner).await.unwrap().unwrap(),
        MachineState::Running as i32
    );
    f.stop(&running.machine_id).await.unwrap();
    assert_eq!(
        next_state(&mut running_owner).await.unwrap().unwrap(),
        MachineState::Stopped as i32
    );
    // Open streams keep running and stopped machines far beyond the lease.
    f.sweep_after(Duration::from_millis(500)).await;
    for id in [&kept.machine_id, &running.machine_id, &stopped.machine_id] {
        assert_ne!(f.state(id).await, MachineState::Destroyed as i32);
    }
    // Two owners vanish without destroying anything: nothing is reclaimed inside the lease.
    drop((running_owner, stopped_owner));
    f.sweep_after(Duration::from_millis(100)).await;
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 3);
    f.sweep_after(Duration::from_millis(350)).await;
    for id in [&running.machine_id, &stopped.machine_id] {
        assert_eq!(f.state(id).await, MachineState::Destroyed as i32);
    }
    assert_eq!(
        f.state(&kept.machine_id).await,
        MachineState::Running as i32
    );
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    // A reclaimed machine tells a late owner so, and the stream ends.
    let mut late = f.own(&running.machine_id).await;
    assert_eq!(
        next_state(&mut late).await.unwrap().unwrap(),
        MachineState::Destroyed as i32
    );
    assert!(next_state(&mut late).await.is_none());
    // The owner of a machine that is destroyed hears it and the stream ends.
    assert_eq!(
        next_state(&mut kept_owner).await.unwrap().unwrap(),
        MachineState::Running as i32
    );
    f.destroy(&kept.machine_id).await.unwrap();
    assert_eq!(
        next_state(&mut kept_owner).await.unwrap().unwrap(),
        MachineState::Destroyed as i32
    );
    assert!(next_state(&mut kept_owner).await.is_none());
    let unknown =
        MachinesService::own_machine(&f.service, Request::new(machine_ref("nobody"))).await;
    assert_eq!(unknown.err().unwrap().code(), Code::NotFound);
}

#[tokio::test]
async fn a_new_owner_replaces_the_previous_one_whose_end_no_longer_matters() {
    let f = fixture_with_lease(&[], 4, Duration::from_millis(300));
    let machine = f.start("o1", "web").await.unwrap();
    let mut first = f.own(&machine.machine_id).await;
    assert!(next_state(&mut first).await.unwrap().is_ok());
    let mut second = f.own(&machine.machine_id).await;
    assert!(next_state(&mut second).await.unwrap().is_ok());
    // The first owner is told, and its stream ends.
    let replaced = next_state(&mut first).await.unwrap().unwrap_err();
    assert_eq!(replaced.code(), Code::Aborted);
    assert!(next_state(&mut first).await.is_none());
    drop(first);
    // The first stream's end does not count: the second keeps the machine for as long as it is open.
    f.sweep_after(Duration::from_millis(500)).await;
    assert_eq!(
        f.state(&machine.machine_id).await,
        MachineState::Running as i32
    );
    drop(second);
    f.sweep_after(Duration::from_millis(100)).await;
    assert_eq!(
        f.state(&machine.machine_id).await,
        MachineState::Running as i32
    );
    f.sweep_after(Duration::from_millis(350)).await;
    assert_eq!(
        f.state(&machine.machine_id).await,
        MachineState::Destroyed as i32
    );
}

#[tokio::test]
async fn a_new_machine_has_one_lease_to_get_its_first_owner() {
    let f = fixture_with_lease(&[], 4, Duration::from_millis(300));
    let owned = f.start("g1", "owned").await.unwrap();
    let orphan = f.start("g2", "orphan").await.unwrap();
    f.sweep_after(Duration::from_millis(200)).await;
    let _owner = f.own(&owned.machine_id).await;
    assert_eq!(
        f.state(&orphan.machine_id).await,
        MachineState::Running as i32
    );
    // The creator that never attached loses the machine; the one that attached in time keeps it.
    f.sweep_after(Duration::from_millis(200)).await;
    assert_eq!(
        f.state(&orphan.machine_id).await,
        MachineState::Destroyed as i32
    );
    assert_eq!(
        f.state(&owned.machine_id).await,
        MachineState::Running as i32
    );
}

#[tokio::test]
async fn a_reclaim_that_cannot_confirm_the_exit_keeps_the_volume_until_it_can() {
    let f = fixture_with_lease(&[], 4, Duration::from_millis(200));
    f.create_volume("data", None).await.unwrap();
    let machine = f.start_mounting("v1", &[("data", "/data")]).await.unwrap();
    let owner = f.own(&machine.machine_id).await;
    f.probe.stop_fails.store(true, Ordering::SeqCst);
    drop(owner);
    f.sweep_after(Duration::from_millis(300)).await;
    // Reported, and everything the machine owns stays held.
    let stuck =
        MachinesService::get_machine(&f.service, Request::new(machine_ref(&machine.machine_id)))
            .await
            .unwrap()
            .into_inner();
    assert_eq!(stuck.state, MachineState::CleanupFailed as i32);
    assert_eq!(stuck.cleanup_failure, "machine cleanup failed");
    assert!(f.volume("data").await.unwrap().mounted);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    // Once the exit is confirmed, the next sweep after the lease releases it.
    f.probe.stop_fails.store(false, Ordering::SeqCst);
    f.sweep_after(Duration::from_millis(250)).await;
    assert_eq!(
        f.state(&machine.machine_id).await,
        MachineState::Destroyed as i32
    );
    assert!(f.unmounted("data").await);
}

#[cfg(unix)]
#[tokio::test]
async fn a_connection_that_goes_silent_loses_its_machines_within_the_advertised_bound() {
    use tokio_stream::StreamExt;
    let grace = Duration::from_millis(400);
    let f = fixture_with_lease(&[], 4, grace);
    let machine = f.start("k1", "silent").await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let (interval, timeout) = keepalive(grace);
    tokio::spawn(
        tonic::transport::Server::builder()
            .http2_keepalive_interval(Some(interval))
            .http2_keepalive_timeout(Some(timeout))
            .add_service(wire::machines_service_server::MachinesServiceServer::new(
                f.service.clone(),
            ))
            .serve_with_incoming(tokio_stream::wrappers::UnixListenerStream::new(listener)),
    );
    // A client that opens the owner stream and then stops answering anything, as a frozen
    // process does: its runtime thread blocks, so it never acknowledges a ping.
    let (owning, owned) = std::sync::mpsc::channel();
    let id = machine.machine_id.clone();
    let client = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let connector = tower::service_fn(move |_| {
                    let socket = socket.clone();
                    async move {
                        tokio::net::UnixStream::connect(socket)
                            .await
                            .map(hyper_util::rt::TokioIo::new)
                    }
                });
                let channel = tonic::transport::Endpoint::from_static("http://localhost")
                    .connect_with_connector(connector)
                    .await
                    .unwrap();
                let mut client = tonic::client::Grpc::new(channel);
                client.ready().await.unwrap();
                let mut stream = client
                    .server_streaming(
                        Request::new(machine_ref(&id)),
                        tonic::codegen::http::uri::PathAndQuery::from_static(
                            "/nestlet.machines.v1.MachinesService/OwnMachine",
                        ),
                        tonic::codec::ProstCodec::<wire::OwnMachineRequest, wire::Machine>::default(
                        ),
                    )
                    .await
                    .unwrap()
                    .into_inner();
                stream.next().await.unwrap().unwrap();
                owning.send(()).unwrap();
                std::thread::sleep(Duration::from_secs(3));
            })
    });
    // The server runs on this thread, so wait without blocking it.
    while owned.try_recv().is_err() {
        assert!(
            !client.is_finished(),
            "the client failed before it owned the machine"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let frozen = Instant::now();
    let bound = reclaim_bound(grace);
    while f.state(&machine.machine_id).await != MachineState::Destroyed as i32 {
        assert!(
            frozen.elapsed() < bound + Duration::from_millis(500),
            "still alive after {:?}, bound {bound:?}",
            frozen.elapsed()
        );
        f.sweep_after(Duration::from_millis(25)).await;
    }
    // Not before the connection was found dead and the lease passed.
    assert!(frozen.elapsed() > grace, "{:?}", frozen.elapsed());
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    client.join().unwrap();
}

#[tokio::test]
async fn expiry_that_cannot_confirm_the_exit_stays_visible_and_is_retried() {
    let f = fixture_with_lease(&[], 4, Duration::from_millis(200));
    let machine = f.start("x1", "stuck").await.unwrap();
    // Nobody ever attached: the grace from creation has passed.
    f.probe.stop_fails.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(250));
    f.service.expire();
    let inspect =
        || MachinesService::get_machine(&f.service, Request::new(machine_ref(&machine.machine_id)));
    let stuck = inspect().await.unwrap().into_inner();
    assert_eq!(stuck.state, wire::MachineState::CleanupFailed as i32);
    assert_eq!(stuck.cleanup_failure, "machine cleanup failed");
    f.probe.stop_fails.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(250));
    f.service.expire();
    assert_eq!(
        inspect().await.unwrap().into_inner().state,
        wire::MachineState::Destroyed as i32
    );
}

fn install_stream_image(f: &Fixture) {
    let payload = vec![b'x'; 8 << 20];
    let layer = crate::images::tests::layer(&[("large", Some(&payload))]);
    let (archive, _) = crate::images::tests::archive(&[layer], crate::images::tests::CREATED);
    let path = f._dir.path().join("stream-image.tar");
    fs::write(&path, archive).unwrap();
    ImageCatalog::open(&f.store, crate::ImageLimits::default())
        .unwrap()
        .load(&path, Some("stream-image"), Actor::Unrestricted)
        .unwrap();
}

async fn full_save_stream(
    f: &Fixture,
) -> tokio::sync::mpsc::Receiver<Result<wire::SaveImageResponse, Status>> {
    install_stream_image(f);
    let receiver = f
        .service
        .op_save_image(wire::SaveImageRequest {
            host_id: String::new(),
            reference: "stream-image".into(),
        })
        .await
        .unwrap()
        .into_inner()
        .into_inner();
    tokio::time::timeout(Duration::from_secs(10), async {
        while receiver.len() < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("image stream did not fill");
    receiver
}

#[tokio::test]
async fn shutdown_cancels_a_full_image_stream() {
    let f = fixture(&[], 2);
    let mut receiver = full_save_stream(&f).await;
    let service = f.service.clone();
    tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false))),
    )
    .await
    .expect("shutdown waited on a full image stream")
    .unwrap()
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while receiver.recv().await.is_some() {}
    })
    .await
    .expect("image stream stayed open after shutdown");
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    catalog.remove("stream-image", Actor::Unrestricted).unwrap();
}

#[tokio::test]
async fn dropping_a_full_image_stream_releases_the_image() {
    let f = fixture(&[], 2);
    let receiver = full_save_stream(&f).await;
    drop(receiver);
    let inner = f.service.inner().unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while inner.gate.lock().unwrap().streams != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("image producer did not exit after receiver cancellation");
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    catalog.remove("stream-image", Actor::Unrestricted).unwrap();
}

#[tokio::test]
async fn shutdown_cancels_a_full_file_download() {
    let f = fixture(&[], 2);
    let machine = f
        .start("download-shutdown", "download-shutdown")
        .await
        .unwrap();
    f.probe
        .files
        .lock()
        .unwrap()
        .insert("/tmp/large".into(), vec![b'x'; FILE_CHUNK * 8]);
    let mut receiver = f
        .service
        .op_download_machine_file(
            me(),
            wire::DownloadMachineFileRequest {
                machine_id: machine.machine_id,
                path: "/tmp/large".into(),
                max_bytes: 0,
            },
        )
        .await
        .unwrap()
        .into_inner()
        .into_inner();
    tokio::time::timeout(Duration::from_secs(3), async {
        while receiver.len() < 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("file download did not fill");
    let service = f.service.clone();
    tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false))),
    )
    .await
    .expect("shutdown waited on a full file download")
    .unwrap()
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while receiver.recv().await.is_some() {}
    })
    .await
    .expect("file download stayed open after shutdown");
}

#[tokio::test]
async fn shutdown_cancels_a_full_owner_stream() {
    let f = fixture(&[], 2);
    let machine = f.start("owner-shutdown", "owner-shutdown").await.unwrap();
    let mut receiver = f.own(&machine.machine_id).await.into_inner();
    tokio::time::timeout(Duration::from_secs(3), async {
        while receiver.len() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("owner stream did not fill");
    f.stop(&machine.machine_id).await.unwrap();
    tokio::task::yield_now().await;
    let service = f.service.clone();
    tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false))),
    )
    .await
    .expect("shutdown waited on a full owner stream")
    .unwrap()
    .unwrap();
    assert!(receiver.recv().await.is_some());
    assert!(
        tokio::time::timeout(Duration::from_secs(3), receiver.recv())
            .await
            .expect("owner stream stayed open after shutdown")
            .is_none()
    );
}

#[tokio::test]
async fn dropping_a_full_owner_stream_releases_ownership() {
    let f = fixture_with_lease(&[], 2, Duration::from_millis(100));
    let machine = f.start("owner-drop", "owner-drop").await.unwrap();
    let receiver = f.own(&machine.machine_id).await.into_inner();
    tokio::time::timeout(Duration::from_secs(3), async {
        while receiver.len() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("owner stream did not fill");
    drop(receiver);
    let inner = f.service.inner().unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while inner.gate.lock().unwrap().streams != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("owner producer did not exit after receiver cancellation");
    f.sweep_after(Duration::from_millis(150)).await;
    let state =
        MachinesService::get_machine(&f.service, Request::new(machine_ref(&machine.machine_id)))
            .await
            .unwrap()
            .into_inner()
            .state;
    assert_eq!(state, MachineState::Destroyed as i32);
}

#[tokio::test]
async fn image_admission_racing_shutdown_is_cancelled_or_refused() {
    let f = fixture(&[], 2);
    install_stream_image(&f);
    let service = f.service.clone();
    let shutdown = tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false)));
    let admitted = f
        .service
        .op_save_image(wire::SaveImageRequest {
            host_id: String::new(),
            reference: "stream-image".into(),
        })
        .await;
    tokio::time::timeout(Duration::from_secs(10), shutdown)
        .await
        .expect("shutdown did not settle the racing image stream")
        .unwrap()
        .unwrap();
    match admitted {
        Ok(response) => {
            let mut receiver = response.into_inner().into_inner();
            tokio::time::timeout(Duration::from_secs(3), async {
                while receiver.recv().await.is_some() {}
            })
            .await
            .expect("racing image stream stayed open after shutdown");
        }
        Err(error) => assert_eq!(error.code(), Code::Unavailable),
    }
    let error = f
        .service
        .op_save_image(wire::SaveImageRequest {
            host_id: String::new(),
            reference: "stream-image".into(),
        })
        .await
        .expect_err("shutdown accepted a new image stream");
    assert_eq!(error.code(), Code::Unavailable);
}

#[tokio::test]
async fn owner_admission_racing_shutdown_is_cancelled_or_refused() {
    let f = fixture(&[], 2);
    let machine = f.start("owner-race", "owner-race").await.unwrap();
    let service = f.service.clone();
    let shutdown = tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false)));
    let admitted = f
        .service
        .op_own_machine(me(), machine_ref(&machine.machine_id))
        .await;
    tokio::time::timeout(Duration::from_secs(10), shutdown)
        .await
        .expect("shutdown did not settle the racing stream")
        .unwrap()
        .unwrap();
    match admitted {
        Ok(response) => {
            let mut receiver = response.into_inner().into_inner();
            tokio::time::timeout(Duration::from_secs(3), async {
                while receiver.recv().await.is_some() {}
            })
            .await
            .expect("racing owner stream stayed open after shutdown");
        }
        Err(error) => assert_eq!(error.code(), Code::Unavailable),
    }
    let error = f
        .service
        .op_own_machine(me(), machine_ref(&machine.machine_id))
        .await
        .expect_err("shutdown accepted a new owner stream");
    assert_eq!(error.code(), Code::Unavailable);
}

#[tokio::test]
async fn shutdown_destroys_every_machine_and_refuses_new_starts() {
    let f = fixture(&[], 4);
    let first = f.start("s1", "one").await.unwrap();
    f.start("s2", "two").await.unwrap();
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 2);
    let service = f.service.clone();
    tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    let state =
        MachinesService::get_machine(&f.service, Request::new(machine_ref(&first.machine_id)))
            .await
            .unwrap()
            .into_inner()
            .state;
    assert_eq!(state, wire::MachineState::Destroyed as i32);
    let refused = f.start("s3", "three").await.unwrap_err();
    assert_eq!(refused.code(), Code::Unavailable, "{refused:?}");
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn ending_embedded_machines_leaves_the_applications_children_alone() {
    let storage = Arc::new(crate::RuntimeStorage::scratch());
    let owner = storage.process_owner().unwrap();
    let backend =
        crate::QemuBackend::new("unused".into(), "unused".into()).with_process_owner(owner.clone());
    let mut application = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let ended = kill_processes(&backend);
    std::thread::sleep(Duration::from_millis(50));
    let alive = application.try_wait().unwrap().is_none();
    let _ = application.kill();
    let _ = application.wait();
    ended.unwrap();
    assert!(owner.is_closing());
    assert!(alive, "closing the runtime killed the application's child");
}

#[tokio::test]
async fn shutdown_retries_a_cleanup_it_cannot_confirm_until_it_works() {
    let f = fixture(&[], 4);
    f.start("t1", "stuck").await.unwrap();
    f.probe.stop_fails.store(true, Ordering::SeqCst);
    let service = f.service.clone();
    let work = std::thread::spawn(move || service.shutdown(&AtomicBool::new(false)));
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !work.is_finished(),
        "a machine that is still up ended the shutdown"
    );
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    // The cleanup works on a later attempt: the shutdown ends with every machine destroyed.
    f.probe.stop_fails.store(false, Ordering::SeqCst);
    work.join().unwrap().unwrap();
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_repeated_restart_or_seal_returns_the_first_outcome_and_a_changed_one_is_refused() {
    let f = fixture(&[], 4);
    let machine = f.start("p1", "web").await.unwrap();
    let seal = |disk: &str, request: &str| {
        MachinesService::seal_machine(
            &f.service,
            Request::new(wire::SealMachineRequest {
                machine_id: machine.machine_id.clone(),
                disk_id: disk.into(),
                timeout_ms: 0,
                request_id: request.into(),
            }),
        )
    };
    let first = seal("gen1", "s1").await.unwrap().into_inner();
    // The reply was lost: the retry gets the same disk although the machine has stopped.
    assert_eq!(seal("gen1", "s1").await.unwrap().into_inner(), first);
    assert_eq!(
        seal("gen2", "s1").await.unwrap_err().code(),
        tonic::Code::AlreadyExists
    );
    assert_eq!(
        seal("gen1", "").await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
    let restart = |request: &str, timeout: u32| {
        MachinesService::restart_machine(
            &f.service,
            Request::new(wire::RestartMachineRequest {
                machine_id: machine.machine_id.clone(),
                start_timeout_ms: timeout,
                request_id: request.into(),
            }),
        )
    };
    let up = restart("r1", 0).await.unwrap().into_inner();
    assert_eq!(up.state, wire::MachineState::Running as i32);
    // Running now, yet the repeat is not an error and boots nothing.
    assert_eq!(restart("r1", 0).await.unwrap().into_inner(), up);
    assert_eq!(f.probe.restarts.load(Ordering::SeqCst), 1);
    assert_eq!(
        restart("r1", 5000).await.unwrap_err().code(),
        tonic::Code::AlreadyExists
    );
    // A new request on a running machine is still a precondition failure.
    assert_eq!(
        restart("r2", 0).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
}

#[tokio::test]
async fn a_guest_that_exits_on_its_own_leaves_a_stopped_machine_that_restarts() {
    let f = fixture(&[], 4);
    let machine = f.start("g1", "web").await.unwrap();
    let state = |id: &str| {
        let id = id.to_owned();
        let service = f.service.clone();
        async move {
            MachinesService::get_machine(&service, Request::new(machine_ref(&id)))
                .await
                .unwrap()
                .into_inner()
                .state
        }
    };
    f.probe.exited.store(true, Ordering::SeqCst);
    // Operations on the dead guest say so instead of failing inside the host.
    let error = f
        .exec(wire::ExecMachineCommandRequest {
            machine_id: machine.machine_id.clone(),
            argv: vec!["true".into()],
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::FailedPrecondition);
    assert_eq!(error.message(), "the guest exited");
    assert_eq!(
        state(&machine.machine_id).await,
        wire::MachineState::Stopped as i32
    );
    // Nothing is stuck: it restarts from its retained disks and runs again.
    f.probe.exited.store(false, Ordering::SeqCst);
    let restarted = MachinesService::restart_machine(
        &f.service,
        Request::new(wire::RestartMachineRequest {
            machine_id: machine.machine_id.clone(),
            start_timeout_ms: 0,
            request_id: "g-restart".into(),
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert_eq!(restarted.state, wire::MachineState::Running as i32);
    // Inspect notices an exit nobody has operated on yet; stop then succeeds and destroy cleans.
    f.probe.exited.store(true, Ordering::SeqCst);
    assert_eq!(
        state(&machine.machine_id).await,
        wire::MachineState::Stopped as i32
    );
    f.probe.exited.store(false, Ordering::SeqCst);
    let again = f.start("g2", "other").await.unwrap();
    f.probe.exited.store(true, Ordering::SeqCst);
    assert_eq!(
        f.stop(&again.machine_id).await.unwrap().state,
        wire::MachineState::Stopped as i32
    );
    f.probe.exited.store(false, Ordering::SeqCst);
    assert_eq!(
        f.destroy(&machine.machine_id).await.unwrap().state,
        wire::MachineState::Destroyed as i32
    );
}

#[tokio::test]
async fn pulling_is_refused_without_a_registry_or_with_a_bad_reference() {
    let f = fixture(&[], 1);
    let pull = |reference: &str| {
        MachinesService::pull_image(
            &f.service,
            Request::new(wire::PullImageRequest {
                reference: reference.into(),
                platform: String::new(),
            }),
        )
    };
    assert_eq!(
        pull("debian:12").await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
    assert_eq!(
        pull("Not A Reference").await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
    let negotiated = MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest::default()),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!negotiated.image_pull);
    assert!(negotiated.registries.is_empty());
}

#[tokio::test]
async fn a_destroyed_machines_id_goes_stale_when_its_name_moves() {
    let f = fixture(&[], 4);
    let old = f.start("a", "web").await.unwrap();
    let child = f.fork("fork-1", "web", "child").await.unwrap();
    assert_ne!(child.machine_id, old.machine_id);
    f.destroy(&old.machine_id).await.unwrap();
    let new = f.start("b", "web").await.unwrap();
    let boots = f.probe.boots.load(Ordering::SeqCst);
    // The old handle selects nothing; the name selects the machine that holds it now.
    assert_eq!(
        f.fork("fork-2", &old.machine_id, "x")
            .await
            .unwrap_err()
            .code(),
        Code::NotFound
    );
    let selected = f.fork("fork-3", "web", "y").await.unwrap();
    assert!(!selected.machine_id.is_empty());
    // Replaying the first fork cannot select the replacement.
    assert_eq!(
        f.fork("fork-1", "web", "child").await.unwrap_err().code(),
        Code::AlreadyExists
    );
    assert_eq!(
        f.probe.boots.load(Ordering::SeqCst),
        boots + 2,
        "only fork-3 booted"
    );
    assert_ne!(new.machine_id, old.machine_id);
}

#[tokio::test]
async fn a_source_that_is_one_machines_id_and_anothers_name_is_ambiguous() {
    let f = fixture(&[], 4);
    let a = f.start("a", "a").await.unwrap();
    f.start("b", &a.machine_id).await.unwrap();
    let boots = f.probe.boots.load(Ordering::SeqCst);
    let error = f.fork("fork", &a.machine_id, "c").await.unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    // An image tag is never a machine, and nothing else is retried in its place.
    assert_eq!(
        f.fork("tag", "app:1", "d").await.unwrap_err().code(),
        Code::NotFound
    );
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), boots);
}

#[tokio::test]
async fn a_volume_handle_goes_stale_when_its_name_is_created_again() {
    let f = fixture(&[], 4);
    let first = f.create_volume("data", None).await.unwrap();
    assert!(!first.id.is_empty());
    f.remove_volume("data").await.unwrap();
    let second = f.create_volume("data", None).await.unwrap();
    assert_ne!(first.id, second.id);
    let open =
        |id: &str| MachinesService::get_volume(&f.service, Request::new(volume_key("data", id)));
    assert_eq!(open(&first.id).await.unwrap_err().code(), Code::NotFound);
    assert_eq!(open(&second.id).await.unwrap().into_inner().id, second.id);
    assert_eq!(open("").await.unwrap().into_inner().id, second.id);
    let mount = |id: &str| wire::Mount {
        volume_id: id.into(),
        ..mount("data", "/data")
    };
    let stale = f
        .start_with(wire::CreateMachineRequest {
            request_id: "stale".into(),
            mounts: vec![mount(&first.id)],
            ..request()
        })
        .await
        .unwrap_err();
    assert_eq!(stale.code(), Code::NotFound);
    let removal =
        MachinesService::delete_volume(&f.service, Request::new(volume_key("data", &first.id)))
            .await;
    assert_eq!(removal.unwrap_err().code(), Code::NotFound);
    assert!(f.volume("data").await.is_ok(), "the new volume survived");
    let machine = f
        .start_with(wire::CreateMachineRequest {
            request_id: "fresh".into(),
            mounts: vec![mount(&second.id)],
            ..request()
        })
        .await
        .unwrap();
    assert_eq!(machine.mounts.len(), 1);
}

#[tokio::test]
async fn a_snapshot_handle_goes_stale_when_its_name_is_taken_again() {
    let f = fixture(&[], 4);
    let machine = f.start("a", "").await.unwrap();
    let first = f.snapshot("s1", &machine.machine_id, "snap").await.unwrap();
    f.remove_snapshot("snap").await.unwrap();
    let second = f.snapshot("s2", &machine.machine_id, "snap").await.unwrap();
    assert!(!first.id.is_empty());
    assert_ne!(first.id, second.id);
    for stale in [
        MachinesService::get_snapshot(&f.service, Request::new(snapshot_key("snap", &first.id)))
            .await
            .unwrap_err(),
        MachinesService::delete_snapshot(&f.service, Request::new(snapshot_key("snap", &first.id)))
            .await
            .unwrap_err(),
        MachinesService::restore_snapshot(
            &f.service,
            Request::new(wire::RestoreSnapshotRequest {
                request_id: "r-stale".into(),
                snapshot: "snap".into(),
                snapshot_id: first.id.clone(),
                ..Default::default()
            }),
        )
        .await
        .unwrap_err(),
    ] {
        assert_eq!(stale.code(), Code::NotFound, "{}", stale.message());
    }
    assert_eq!(f.open_snapshot("snap").await.unwrap().id, second.id);
    let restored = MachinesService::restore_snapshot(
        &f.service,
        Request::new(wire::RestoreSnapshotRequest {
            request_id: "r-ok".into(),
            snapshot: "snap".into(),
            snapshot_id: second.id.clone(),
            ..Default::default()
        }),
    )
    .await;
    assert!(restored.is_ok());
}

#[tokio::test]
async fn a_replayed_start_returns_its_machine_after_what_it_named_is_gone() {
    let f = fixture(&[], 4);
    f.create_volume("data", None).await.unwrap();
    let first = f
        .start_mounting("with-volume", &[("data", "/data")])
        .await
        .unwrap();
    f.destroy(&first.machine_id).await.unwrap();
    f.remove_volume("data").await.unwrap();
    let boots = f.probe.boots.load(Ordering::SeqCst);
    let again = f
        .start_mounting("with-volume", &[("data", "/data")])
        .await
        .unwrap();
    assert_eq!(again.machine_id, first.machine_id);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), boots);

    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let (bytes, digest) = crate::images::tests::archive(
        &[crate::images::tests::rootfs()],
        crate::images::tests::CREATED,
    );
    let file = f._dir.path().join("app.tar");
    fs::write(&file, bytes).unwrap();
    catalog
        .load(&file, Some("app"), Actor::Unrestricted)
        .unwrap();
    let request = wire::CreateMachineRequest {
        request_id: "image".into(),
        disk_id: String::new(),
        image: Some(wire::ImageRef {
            host_id: String::new(),
            reference: "app".into(),
        }),
        ..request()
    };
    let original = f.start_with(request.clone()).await.unwrap();
    assert_eq!(original.image_digest, digest);
    catalog.remove("app", Actor::Unrestricted).unwrap();
    let boots = f.probe.boots.load(Ordering::SeqCst);
    let replay = f.start_with(request).await.unwrap();
    assert_eq!(replay.machine_id, original.machine_id);
    assert_eq!(
        f.probe.boots.load(Ordering::SeqCst),
        boots,
        "the replay booted nothing"
    );
}

fn build_fixture(networks: &[&str]) -> Fixture {
    let mut f = fixture(networks, 4);
    let service = std::mem::replace(&mut f.service, Service::unconfigured());
    f.service = service.with_build(crate::build::BuildSettings {
        disk_id: "base".into(),
        networks: networks.iter().map(|n| (*n).to_owned()).collect(),
        cache_bytes: 16 << 20,
        max_context_bytes: 1 << 20,
        output_bytes: 16 << 20,
        cpus: 1,
        memory_mib: 256,
    });
    f
}

#[tokio::test]
async fn local_streams_reject_missing_headers_and_preserve_input_errors() {
    let f = build_fixture(&[]);
    let load = f
        .service
        .load_image_stream(
            me(),
            tokio_stream::iter([Ok(wire::LoadImageRequest::default())]),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(load.code(), Code::InvalidArgument);

    let build = f
        .service
        .build_image_stream(
            me(),
            tokio_stream::iter([Err(Status::unavailable("input lost"))]),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(build.code(), Code::Unavailable);
    assert_eq!(build.message(), "input lost");

    let upload = f
        .service
        .upload_machine_file_stream(
            me(),
            tokio_stream::iter([Ok(wire::UploadMachineFileRequest::default())]),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(upload.code(), Code::InvalidArgument);

    let process = f
        .service
        .run_machine_process_stream(
            me(),
            tokio_stream::iter([Ok(wire::RunMachineProcessRequest::default())]),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(process.code(), Code::InvalidArgument);
}

fn build_header(dockerfile: &str) -> wire::BuildHeader {
    wire::BuildHeader {
        tag: "app:1".into(),
        source: Some(wire::build_header::Source::Dockerfile(dockerfile.into())),
        ..Default::default()
    }
}

/// Runs a build whose empty context is already staged.
fn run_build(
    f: &Fixture,
    header: wire::BuildHeader,
    cancel: &AtomicBool,
) -> Result<wire::BuildImageResponse, Status> {
    let inner = f.service.inner().unwrap();
    let dir = inner.begin_build()?;
    fs::write(dir.input().join("context.tar"), [0u8; 1024]).unwrap();
    inner.build(me(), header, &dir, cancel)
}

#[tokio::test]
async fn a_host_without_build_settings_says_so() {
    let f = fixture(&[], 4);
    let error = f.service.inner().unwrap().begin_build().unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(error.message().starts_with("unsupported capability: build"));
    assert_reason(&error, "unsupported_capability", &[("capability", "build")]);
    let negotiated = MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!negotiated.build);
    assert_eq!(negotiated.max_context_bytes, 0);
}

#[test]
fn an_invalid_build_is_refused_before_a_vm_boots() {
    let f = build_fixture(&["br0"]);
    let cancel = AtomicBool::new(false);
    let mut cases = vec![
        (
            build_header("FROM scratch\nADD x /y\n"),
            Code::InvalidArgument,
            "line 2",
        ),
        (build_header("FROM absent:1\n"), Code::NotFound, "absent:1"),
        (build_header("RUN x\n"), Code::InvalidArgument, "FROM"),
    ];
    let mut network = build_header("FROM scratch\n");
    network.network = "br9".into();
    cases.push((network, Code::InvalidArgument, "not approved"));
    let mut tag = build_header("FROM scratch\n");
    tag.tag = String::new();
    cases.push((tag, Code::InvalidArgument, ""));
    for (header, code, text) in cases {
        let error = run_build(&f, header, &cancel).unwrap_err();
        assert_eq!(error.code(), code, "{}", error.message());
        assert!(error.message().contains(text), "{}", error.message());
    }
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
}

#[cfg(target_os = "linux")]
fn plan_header(steps: Vec<wire::BuildStep>) -> wire::BuildHeader {
    wire::BuildHeader {
        tag: "app:1".into(),
        source: Some(wire::build_header::Source::Plan(wire::BuildPlan {
            base: "scratch".into(),
            steps,
            args: Vec::new(),
        })),
        ..Default::default()
    }
}

#[cfg(target_os = "linux")]
fn workdir_step(path: &str) -> wire::BuildStep {
    wire::BuildStep {
        step: Some(wire::build_step::Step::Workdir(path.into())),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn an_invalid_plan_is_refused_before_a_vm_boots_and_a_valid_one_reaches_the_builder() {
    let f = build_fixture(&[]);
    let cancel = AtomicBool::new(false);
    let error = run_build(&f, plan_header(vec![workdir_step("relative")]), &cancel).unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    assert!(
        error.message().starts_with("step 1: workdir"),
        "{}",
        error.message()
    );
    let neither = wire::BuildHeader {
        tag: "app:1".into(),
        ..Default::default()
    };
    let error = run_build(&f, neither, &cancel).unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
    // A plan goes the way a Dockerfile text does: the builder runs it and its failure is the build's.
    *f.probe.failing.lock().unwrap() = Some("nestlet-build");
    let error = run_build(&f, plan_header(vec![workdir_step("/w")]), &cancel).unwrap_err();
    assert_eq!(error.code(), Code::Aborted);
    assert_reason(&error, "build_failed", &[]);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 1);
}

#[test]
fn a_refused_context_names_only_its_path() {
    use crate::build::context::ContextError;
    let refusal = build::context_status(ContextError::Invalid {
        path: "../x".into(),
        message: "an entry path must not hold \"..\" segments".into(),
    });
    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_reason(&refusal, "build_context_invalid", &[("path", "../x")]);
    let large = build::context_status(ContextError::TooLarge);
    assert_eq!(large.code(), Code::ResourceExhausted);
    let framing = build::context_status(ContextError::Malformed("data first".into()));
    assert_eq!(framing.code(), Code::InvalidArgument);
}

#[cfg(target_os = "linux")]
#[test]
fn a_failing_step_aborts_with_its_output_and_leaves_nothing_behind() {
    let f = build_fixture(&[]);
    *f.probe.failing.lock().unwrap() = Some("nestlet-build");
    let error = run_build(&f, build_header("FROM scratch\n"), &AtomicBool::new(false)).unwrap_err();
    assert_eq!(error.code(), Code::Aborted);
    // The diagnostics are the message; the details name nothing of the guest's output.
    assert_reason(&error, "build_failed", &[]);
    assert!(
        error.message().contains("failed step: [2/3] RUN false"),
        "{}",
        error.message()
    );
    assert!(error.message().contains("exit code: 1"));
    // One build VM, three volumes (input, output, cache), all gone, no tag, no staging.
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 1);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    let mounts = f.probe.mounts.lock().unwrap()[0].clone();
    assert_eq!(
        mounts
            .iter()
            .map(|(_, path)| path.as_str())
            .collect::<Vec<_>>(),
        ["/in", "/out", "/var/lib/buildkit"]
    );
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    assert!(catalog.list().unwrap().is_empty());
    assert_eq!(
        fs::read_dir(f.scratch().join("build/work"))
            .unwrap()
            .count(),
        0
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_cancelled_build_stops_its_vm() {
    let f = build_fixture(&[]);
    f.probe.hang_builds.store(true, Ordering::SeqCst);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        flag.store(true, Ordering::SeqCst);
    });
    let error = run_build(&f, build_header("FROM scratch\n"), &cancel).unwrap_err();
    stopper.join().unwrap();
    assert_eq!(error.code(), Code::Cancelled);
    assert_eq!(f.probe.cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read_dir(f.scratch().join("build/work"))
            .unwrap()
            .count(),
        0
    );
}

#[cfg(target_os = "linux")]
#[test]
fn prune_frees_the_build_cache_unless_a_build_holds_it() {
    let f = build_fixture(&[]);
    let inner = f.service.inner().unwrap();
    let cache = crate::build::stage::cache_image(&f.store.join("build"), 16 << 20).unwrap();
    let turn = inner.build_turn.lock().unwrap();
    assert_eq!(inner.prune_build_cache(), 0);
    assert!(cache.exists());
    drop(turn);
    assert!(inner.prune_build_cache() > 0);
    assert!(!cache.exists());
}

/// A running machine that booted the local image `app`, and that image's digest.
#[tokio::test]
async fn list_images_walks_pages_by_digest_even_when_a_returned_image_is_removed() {
    let f = fixture(&[], 1);
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let mut digests = Vec::new();
    for i in 0..5 {
        let (bytes, digest) = crate::images::tests::archive(
            &[crate::images::tests::rootfs()],
            &format!("2024-01-02T03:04:0{i}Z"),
        );
        let file = f._dir.path().join(format!("{i}.tar"));
        fs::write(&file, bytes).unwrap();
        catalog
            .load(&file, Some(&format!("t{i}")), Actor::Unrestricted)
            .unwrap();
        digests.push(digest);
    }
    digests.sort();
    let page = |size: i32, token: &str| {
        let request = wire::ListImagesRequest {
            page_size: size,
            page_token: token.into(),
        };
        let service = &f.service;
        async move { service.list_images(Request::new(request)).await }
    };
    let digests_of = |reply: &wire::ListImagesResponse| {
        reply
            .images
            .iter()
            .map(|i| i.digest.clone())
            .collect::<Vec<_>>()
    };
    // Nothing asked: everything, one page.
    let all = page(0, "").await.unwrap().into_inner();
    assert_eq!(
        (digests_of(&all), all.next_page_token.as_str()),
        (digests.clone(), "")
    );

    let first = page(2, "").await.unwrap().into_inner();
    assert_eq!(digests_of(&first), digests[..2]);
    // The image the token names is removed before the next page.
    catalog.remove(&digests[1], Actor::Unrestricted).unwrap();
    let second = page(2, &first.next_page_token).await.unwrap().into_inner();
    assert_eq!(digests_of(&second), digests[2..4]);
    let third = page(2, &second.next_page_token).await.unwrap().into_inner();
    assert_eq!(
        (digests_of(&third), third.next_page_token.as_str()),
        (digests[4..].to_vec(), "")
    );

    for token in ["garbage", "v1.workspaces.6b"] {
        let error = page(2, token).await.unwrap_err();
        assert_eq!(error.code(), tonic::Code::InvalidArgument, "{token}");
    }
    assert_eq!(
        page(-1, "").await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
}

async fn image_machine(f: &Fixture) -> (wire::Machine, String) {
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let (bytes, digest) = crate::images::tests::archive(
        &[crate::images::tests::rootfs()],
        crate::images::tests::CREATED,
    );
    let file = f._dir.path().join("app.tar");
    fs::write(&file, bytes).unwrap();
    catalog
        .load(&file, Some("app"), Actor::Unrestricted)
        .unwrap();
    let machine = f
        .start_with(wire::CreateMachineRequest {
            request_id: "img".into(),
            disk_id: String::new(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: "app".into(),
            }),
            ..request()
        })
        .await
        .unwrap();
    (machine, digest)
}

#[cfg(target_os = "linux")]
fn commit(f: &Fixture, machine: &str, tag: &str) -> Result<wire::Image, Status> {
    f.service.inner().unwrap().commit(
        me(),
        wire::PublishMachineImageRequest {
            machine_id: machine.into(),
            tag: tag.into(),
        },
        &AtomicBool::new(false),
    )
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_commit_publishes_one_layer_and_leaves_the_machine_running() {
    let f = build_fixture(&[]);
    let (machine, digest) = image_machine(&f).await;
    *f.probe.layer.lock().unwrap() = Some(crate::images::tests::layer(&[
        ("etc/added", Some(&b"new\n"[..])),
        ("etc/.wh.hostname2", Some(&b""[..])),
    ]));
    let image = commit(&f, &machine.machine_id, "app:2").unwrap();
    assert_ne!(image.digest, digest);
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    assert_eq!(catalog.inspect("app:2").unwrap().layers.len(), 2);
    assert_eq!(catalog.inspect("app").unwrap().layers.len(), 1);
    // The helper saw the image's disk, the machine's disk and a place for the layer, and is gone.
    let mounts = f.probe.mounts.lock().unwrap().last().unwrap().clone();
    assert_eq!(
        mounts
            .iter()
            .map(|(_, path)| path.as_str())
            .collect::<Vec<_>>(),
        ["/base", "/top", "/out"]
    );
    assert_eq!(f.probe.copies.load(Ordering::SeqCst), 1);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    assert_eq!(
        fs::read_dir(f.scratch().join("build/work"))
            .unwrap()
            .count(),
        0
    );
    // The machine still answers, and the new image boots like any other.
    let shown = MachinesService::exec_machine_command(
        &f.service,
        Request::new(wire::ExecMachineCommandRequest {
            machine_id: machine.machine_id.clone(),
            argv: vec!["echo".into()],
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert!(!shown.into_inner().stdout.is_empty());
    let again = f
        .start_with(wire::CreateMachineRequest {
            request_id: "img2".into(),
            disk_id: String::new(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: "app:2".into(),
            }),
            ..request()
        })
        .await
        .unwrap();
    assert_eq!(again.image_digest, image.digest);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_commit_that_cannot_happen_says_why_and_publishes_nothing() {
    let f = build_fixture(&[]);
    let (machine, _) = image_machine(&f).await;
    let id = machine.machine_id.as_str();
    *f.probe.layer.lock().unwrap() =
        Some(crate::images::tests::layer(&[("etc/x", Some(&b"x"[..]))]));
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let images = || catalog.list().unwrap().len();
    // A system disk machine is sealed instead.
    let disk = f.start("sys", "sys").await.unwrap();
    for (machine, tag, code, text) in [
        (
            disk.machine_id.as_str(),
            "t:1",
            Code::FailedPrecondition,
            "runs an image",
        ),
        ("absent", "t:1", Code::NotFound, ""),
        (id, "", Code::InvalidArgument, ""),
    ] {
        let error = commit(&f, machine, tag).unwrap_err();
        assert_eq!(error.code(), code, "{}", error.message());
        assert!(error.message().contains(text), "{}", error.message());
    }
    // The command fails: no tag, no builder left, the machine unaffected.
    *f.probe.failing.lock().unwrap() = Some("nestlet-commit");
    let error = commit(&f, id, "t:1").unwrap_err();
    assert_eq!(error.code(), Code::Aborted);
    assert_reason(&error, "commit_failed", &[]);
    assert!(error.message().contains("the commit failed"));
    *f.probe.failing.lock().unwrap() = None;
    // The disk cannot be copied: the builder is never started.
    let boots = f.probe.boots.load(Ordering::SeqCst);
    f.probe.copy_fails.store(true, Ordering::SeqCst);
    assert!(commit(&f, id, "t:1").is_err());
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), boots);
    f.probe.copy_fails.store(false, Ordering::SeqCst);
    // A layer that would escape the root is refused by verification.
    *f.probe.layer.lock().unwrap() = Some(crate::images::tests::layer(&[(
        "../escape",
        Some(&b"x"[..]),
    )]));
    assert_eq!(
        commit(&f, id, "t:1").unwrap_err().code(),
        Code::InvalidArgument
    );
    assert_eq!(images(), 1);
    assert!(catalog.inspect("t:1").is_err());
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 2);
    assert_eq!(
        fs::read_dir(f.scratch().join("build/work"))
            .unwrap()
            .count(),
        0
    );
    // Without the build VM the capability is absent.
    let plain = fixture(&[], 4);
    let (machine, _) = image_machine(&plain).await;
    let error = commit(&plain, &machine.machine_id, "t:1").unwrap_err();
    assert_reason(
        &error,
        "unsupported_capability",
        &[("capability", "commit")],
    );
    assert!(
        error
            .message()
            .starts_with("unsupported capability: commit")
    );
}

fn on(network: wire::BridgeNetwork) -> wire::CreateMachineRequest {
    wire::CreateMachineRequest {
        network: Some(network),
        ..request()
    }
}

fn start_on(id: &str, network: wire::BridgeNetwork) -> wire::CreateMachineRequest {
    wire::CreateMachineRequest {
        request_id: id.into(),
        ..on(network)
    }
}

const STATIC_A: (&str, &str) = ("192.168.50.10/24", "192.168.50.1");

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_machine_without_a_network_is_offline_and_nat_must_be_asked_for() {
    let f = networked(&["br0"], Some("br0"), true);
    let offline = f.start("r1", "").await.unwrap();
    assert!(offline.mac.is_empty());
    let nat = f
        .start_with(wire::CreateMachineRequest {
            request_id: "r2".into(),
            nat: Some(wire::NatNetwork {}),
            ..request()
        })
        .await
        .unwrap();
    // NAT is the backend's user-mode netdev, with no bridge or TAP.
    assert_eq!(nat.mac, nestlet_vmm::USER_NETWORK_MAC);
    let networks = f.probe.networks.lock().unwrap();
    assert!(networks[0].is_none());
    assert!(
        matches!(&networks[1], Some(config) if config.bridge.is_none() && config.forwards.is_empty())
    );
    assert!(f.probe.taps.lock().unwrap().is_empty());
}

fn forwarding(port: u32) -> wire::CreateMachineRequest {
    wire::CreateMachineRequest {
        nat: Some(wire::NatNetwork {}),
        guest_tcp_port: port,
        ..request()
    }
}

/// Loads an image into the fixture's catalog as `app`.
fn with_image(f: &Fixture) {
    let catalog = ImageCatalog::open(&f.store, crate::ImageLimits::default()).unwrap();
    let (bytes, _) = crate::images::tests::archive(
        &[crate::images::tests::rootfs()],
        crate::images::tests::CREATED,
    );
    let file = f._dir.path().join("app.tar");
    fs::write(&file, bytes).unwrap();
    catalog
        .load(&file, Some("app"), Actor::Unrestricted)
        .unwrap();
}

async fn get(f: &Fixture, id: &str) -> wire::Machine {
    MachinesService::get_machine(&f.service, Request::new(machine_ref(id)))
        .await
        .unwrap()
        .into_inner()
}

async fn capabilities(f: &Fixture) -> wire::NegotiateCapabilitiesResponse {
    MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner()
}

#[tokio::test]
async fn a_forward_publishes_a_loopback_endpoint_only_while_the_machine_runs() {
    let f = networked(&["br0"], Some("br0"), true);
    let machine = f.start_with(forwarding(8080)).await.unwrap();
    let endpoint = machine.forward.clone().unwrap();
    assert_eq!(endpoint.address, "127.0.0.1");
    assert_eq!((endpoint.guest_tcp_port, endpoint.port > 0), (8080, true));
    // The VM was told to forward exactly this loopback endpoint to the NAT guest.
    {
        let networks = f.probe.networks.lock().unwrap();
        let forwards = &networks[0].as_ref().unwrap().forwards;
        assert_eq!(forwards.len(), 1);
        assert_eq!(
            forwards[0].host.to_string(),
            format!("127.0.0.1:{}", endpoint.port)
        );
        assert_eq!(forwards[0].guest.to_string(), "10.0.2.15:8080");
    }
    assert_eq!(get(&f, &machine.machine_id).await.forward, Some(endpoint));
    assert!(f.stop(&machine.machine_id).await.unwrap().forward.is_none());
    assert!(get(&f, &machine.machine_id).await.forward.is_none());
}

#[tokio::test]
async fn an_image_machine_takes_nat_and_a_forward_but_never_a_bridge() {
    let f = networked(&["br0"], Some("br0"), true);
    with_image(&f);
    let image = || {
        Some(wire::ImageRef {
            host_id: String::new(),
            reference: "app".into(),
        })
    };
    let machine = f
        .start_with(wire::CreateMachineRequest {
            disk_id: String::new(),
            image: image(),
            ..forwarding(9000)
        })
        .await
        .unwrap();
    let endpoint = machine.forward.unwrap();
    assert_eq!(endpoint.address, "127.0.0.1");
    {
        let networks = f.probe.networks.lock().unwrap();
        let config = networks[0].as_ref().unwrap();
        assert!(config.bridge.is_none());
        assert_eq!(config.forwards[0].guest.to_string(), "10.0.2.15:9000");
        assert_eq!(config.forwards[0].host.port(), endpoint.port as u16);
    }
    // Without NAT an image stays offline; a bridge stays refused.
    let offline = f
        .start_with(wire::CreateMachineRequest {
            request_id: "r2".into(),
            disk_id: String::new(),
            image: image(),
            ..request()
        })
        .await
        .unwrap();
    assert!(offline.forward.is_none());
    assert!(f.probe.networks.lock().unwrap()[1].is_none());
    let error = f
        .start_with(wire::CreateMachineRequest {
            request_id: "r3".into(),
            disk_id: String::new(),
            image: image(),
            ..on(dhcp("br0"))
        })
        .await
        .unwrap_err();
    assert_eq!(reason_of(&error), "unsupported_for_image_machines");
}

#[tokio::test]
async fn a_forward_needs_nat_a_valid_port_and_a_backend_that_can_forward() {
    let f = networked(&["br0"], Some("br0"), true);
    let bad = [
        wire::CreateMachineRequest {
            nat: None,
            ..forwarding(80)
        },
        wire::CreateMachineRequest {
            network: Some(dhcp("br0")),
            nat: None,
            ..forwarding(80)
        },
        wire::CreateMachineRequest {
            network: Some(dhcp("br0")),
            ..forwarding(80)
        },
        forwarding(65_536),
    ];
    for request in bad {
        let error = f.start_with(request).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{error}");
    }
    let plain = fixture(&["br0"], 8);
    let unsupported = Fixture {
        service: plain.service.with_networks(None, Nat::Available, false),
        ..plain
    };
    let error = unsupported.start_with(forwarding(80)).await.unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert_reason(
        &error,
        "unsupported_capability",
        &[("capability", "tcp_forward")],
    );
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
    assert_eq!(unsupported.probe.boots.load(Ordering::SeqCst), 0);
    assert!(capabilities(&f).await.tcp_forward);
    assert!(!capabilities(&unsupported).await.tcp_forward);
}

#[tokio::test]
async fn a_forward_that_cannot_start_reports_no_endpoint_and_leaves_no_machine() {
    let f = networked(&["br0"], Some("br0"), true);
    *f.probe.boot_failure.lock().unwrap() = Some(false);
    let error = f.start_with(forwarding(8080)).await.unwrap_err();
    assert_eq!(error.code(), Code::Internal, "{error}");
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    // A later start picks its own endpoint.
    let retry = f
        .start_with(wire::CreateMachineRequest {
            request_id: "r2".into(),
            ..forwarding(8080)
        })
        .await
        .unwrap();
    assert!(retry.forward.is_some());
}

#[tokio::test]
async fn a_replayed_forward_returns_the_first_endpoint() {
    let f = networked(&["br0"], Some("br0"), true);
    let first = f.start_with(forwarding(8080)).await.unwrap();
    let again = f.start_with(forwarding(8080)).await.unwrap();
    assert_eq!(first.forward, again.forward);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 1);
    let different = f.start_with(forwarding(8081)).await.unwrap_err();
    assert_eq!(different.code(), Code::AlreadyExists);
}

#[tokio::test]
async fn nat_is_refused_when_the_host_does_not_offer_it_and_never_replaces_a_bridge() {
    let f = networked(&["br0"], Some("br0"), false);
    let error = f
        .start_with(wire::CreateMachineRequest {
            nat: Some(wire::NatNetwork {}),
            ..request()
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert_eq!(
        error.message(),
        "nat network is forbidden by this host: remove \"nat\": false from host.json"
    );
    assert_reason(&error, "network_unavailable", &[]);
    // Allowed but without passt: the message names the package, and no NAT is advertised.
    let plain = fixture(&["br0"], 8);
    let no_passt = Fixture {
        service: plain
            .service
            .with_networks(Some("br0".into()), Nat::NoPasst, true),
        ..plain
    };
    let error = no_passt
        .start_with(wire::CreateMachineRequest {
            nat: Some(wire::NatNetwork {}),
            ..request()
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert_eq!(
        error.message(),
        "nat network needs passt, which this host does not have: install the passt package"
    );
    assert_reason(&error, "network_unavailable", &[]);
    let report = MachinesService::negotiate_capabilities(
        &no_passt.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!report.nat_network);
    let both = wire::CreateMachineRequest {
        nat: Some(wire::NatNetwork {}),
        ..on(dhcp("br0"))
    };
    let both_nat = networked(&["br0"], Some("br0"), true);
    for host in [&f, &both_nat] {
        let error = host.start_with(both.clone()).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{error}");
    }
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
    assert_eq!(both_nat.probe.boots.load(Ordering::SeqCst), 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_empty_bridge_uses_the_default_and_without_one_fails_before_any_tap() {
    let without = networked(&["br0", "br1"], None, false);
    let error = without.start_with(on(dhcp(""))).await.unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert_eq!(error.message(), "no default bridge is configured");
    assert_reason(&error, "network_unavailable", &[]);
    assert_eq!(without.probe.boots.load(Ordering::SeqCst), 0);
    assert!(without.probe.taps.lock().unwrap().is_empty());
    // The named bridge still works: nothing fell back to or from the default.
    without.start_with(on(dhcp("br1"))).await.unwrap();

    let with = networked(&["br0", "br1"], Some("br1"), false);
    with.start_with(on(dhcp(""))).await.unwrap();
    let networks = with.probe.networks.lock().unwrap();
    let bridge = networks[0].as_ref().unwrap().bridge.as_ref().unwrap();
    assert_eq!(bridge.bridge, "br1");
}

#[tokio::test]
async fn a_bridge_outside_the_approved_list_is_named_in_the_refusal() {
    let f = networked(&["br0"], Some("br0"), false);
    let error = f.start_with(on(dhcp("br9"))).await.unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    assert_eq!(error.message(), "bridge is not approved: br9");
    assert_reason(&error, "bridge_not_approved", &[("bridge", "br9")]);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
    assert_eq!(held(&f), 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn invalid_addressing_is_refused_before_any_attachment() {
    let f = networked(&["br0"], Some("br0"), false);
    let neither = wire::BridgeNetwork {
        bridge: "br0".into(),
        addressing: None,
    };
    let cases = [
        (neither, "exactly one"),
        (
            static_on("br0", "192.168.50.10", "192.168.50.1", &[]),
            "CIDR",
        ),
        (
            static_on("br0", "192.168.50.10/31", "192.168.50.1", &[]),
            "prefix",
        ),
        (
            static_on("br0", "192.168.50.10/0", "192.168.50.1", &[]),
            "prefix",
        ),
        (
            static_on("br0", "192.168.50.10/+24", "192.168.50.1", &[]),
            "prefix",
        ),
        (
            static_on("br0", "300.1.1.1/24", "192.168.50.1", &[]),
            "IPv4 address",
        ),
        (
            static_on("br0", "192.168.50.0/24", "192.168.50.1", &[]),
            "network address",
        ),
        (
            static_on("br0", "192.168.50.255/24", "192.168.50.1", &[]),
            "broadcast",
        ),
        (
            static_on("br0", "127.0.0.2/24", "127.0.0.1", &[]),
            "unicast",
        ),
        (
            static_on("br0", "192.168.50.10/24", "192.168.50.10", &[]),
            "equals the address",
        ),
        (
            static_on("br0", "192.168.50.10/24", "192.168.51.1", &[]),
            "on-link",
        ),
        (
            static_on("br0", "192.168.50.10/24", "192.168.50.255", &[]),
            "on-link",
        ),
        (
            static_on("br0", "192.168.50.10/24", "gw", &[]),
            "invalid gateway",
        ),
        (
            static_on(
                "br0",
                "192.168.50.10/24",
                "192.168.50.1",
                &["1.1.1.1", "8.8.8.8", "9.9.9.9", "4.4.4.4"],
            ),
            "at most 3",
        ),
        (
            static_on(
                "br0",
                "192.168.50.10/24",
                "192.168.50.1",
                &["1.1.1.1", "8.8.8.8", "1.1.1.1"],
            ),
            "DNS servers must be distinct",
        ),
        (
            static_on("br0", "192.168.50.10/24", "192.168.50.1", &["dns"]),
            "invalid DNS",
        ),
        (
            static_on("br0", "192.168.50.10/24", "192.168.50.1", &["0.0.0.0"]),
            "unusable DNS",
        ),
    ];
    for (network, reason) in cases {
        let error = f.start_with(on(network.clone())).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{network:?}: {error}");
        assert!(
            error.message().starts_with("invalid network: ") && error.message().contains(reason),
            "{network:?}: {error}"
        );
    }
    let ok = static_on(
        "br0",
        "192.168.50.2/30",
        "192.168.50.1",
        &["1.1.1.1", "8.8.8.8", "9.9.9.9"],
    );
    f.start_with(on(ok)).await.unwrap();
    assert_eq!(
        f.probe.boots.load(Ordering::SeqCst),
        1,
        "only the valid one booted"
    );
    assert_eq!(f.probe.taps.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_address_belongs_to_one_machine_per_bridge_until_it_has_stopped() {
    let f = networked(&["br0", "br1"], Some("br0"), false);
    let (address, gateway) = STATIC_A;
    let first = f
        .start_with(start_on("a", static_on("br0", address, gateway, &[])))
        .await
        .unwrap();
    let error = f
        .start_with(start_on("b", static_on("br0", address, gateway, &[])))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert_eq!(
        error.message(),
        "address already in use: 192.168.50.10 on br0"
    );
    assert_reason(
        &error,
        "address_in_use",
        &[("address", "192.168.50.10"), ("bridge", "br0")],
    );
    assert_eq!(
        f.probe.boots.load(Ordering::SeqCst),
        1,
        "no second machine was attempted"
    );
    assert_eq!(
        f.state(&first.machine_id).await,
        MachineState::Running as i32
    );
    // Other addresses, the same address on another bridge, and any number of DHCP machines
    // are unaffected.
    f.start_with(start_on(
        "c",
        static_on("br0", "192.168.50.11/24", gateway, &[]),
    ))
    .await
    .unwrap();
    f.start_with(start_on("d", static_on("br1", address, gateway, &[])))
        .await
        .unwrap();
    f.start_with(start_on("e", dhcp("br0"))).await.unwrap();
    f.start_with(start_on("f", dhcp("br0"))).await.unwrap();
    assert_eq!(held(&f), 3);
    // The owner stops: its address frees, the others stay held.
    f.stop(&first.machine_id).await.unwrap();
    assert_eq!(held(&f), 2);
    let again = f
        .start_with(start_on("g", static_on("br0", address, gateway, &[])))
        .await
        .unwrap();
    f.destroy(&again.machine_id).await.unwrap();
    assert_eq!(held(&f), 2);
    // A replay of the original request returns its machine rather than a conflict.
    let replay = f
        .start_with(start_on(
            "c",
            static_on("br0", "192.168.50.11/24", gateway, &[]),
        ))
        .await
        .unwrap();
    assert_eq!(replay.state, MachineState::Running as i32);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_failed_start_releases_its_tap_and_address_but_a_failed_cleanup_keeps_them() {
    let f = networked(&["br0"], Some("br0"), false);
    let (address, gateway) = STATIC_A;
    let static_a = |id: &str| start_on(id, static_on("br0", address, gateway, &[]));
    // The boot fails after its TAP exists.
    *f.probe.boot_failure.lock().unwrap() = Some(false);
    assert!(f.start_with(static_a("a")).await.is_err());
    let tap = f.probe.taps.lock().unwrap()[0].clone();
    assert!(tap_closed(&tap), "the TAP went with the failed VM");
    assert_eq!(held(&f), 0);
    // The VM cannot be terminated: it keeps its TAP and its address until destroyed.
    *f.probe.boot_failure.lock().unwrap() = Some(true);
    let error = f.start_with(static_a("b")).await.unwrap_err();
    assert!(error.message().contains("keeps its resources"), "{error}");
    let kept = f.probe.taps.lock().unwrap()[1].clone();
    assert!(tap_is_open(&kept));
    let conflict = f.start_with(static_a("c")).await.unwrap_err();
    assert_eq!(conflict.code(), Code::FailedPrecondition);
    let id = f
        .service
        .inner
        .as_ref()
        .unwrap()
        .registry
        .lock()
        .unwrap()
        .machines
        .values()
        .find(|slot| slot.state() == MachineState::CleanupFailed)
        .map(|slot| slot.id.clone())
        .unwrap();
    f.destroy(&id).await.unwrap();
    assert!(tap_closed(&kept));
    assert_eq!(held(&f), 0);
    f.start_with(static_a("d")).await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_tap_the_host_cannot_create_fails_the_start_and_holds_nothing() {
    let f = fixture(&["br0"], 4);
    let f = Fixture {
        service: f
            .service
            .with_networks(Some("br0".into()), Nat::Forbidden, false)
            .with_tap_source(refusing_tap),
        ..f
    };
    let (address, gateway) = STATIC_A;
    let error = f
        .start_with(on(static_on("br0", address, gateway, &[])))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert_reason(&error, "network_unavailable", &[]);
    assert!(
        error.message().contains("cannot attach the network: "),
        "{error}"
    );
    assert_eq!(held(&f), 0);
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn concurrent_machines_get_their_own_mac_and_tap_and_a_failure_leaves_the_others() {
    let f = networked(&["br0"], Some("br0"), false);
    let (address, gateway) = STATIC_A;
    let (a, b) = tokio::join!(
        f.start_with(start_on("a", static_on("br0", address, gateway, &[]))),
        f.start_with(start_on("b", dhcp("br0"))),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_ne!(a.mac, b.mac);
    assert_eq!(a.mac.len(), 17);
    let first_octet = u8::from_str_radix(&a.mac[..2], 16).unwrap();
    assert_eq!(first_octet & 3, 2, "locally administered unicast");
    let taps = f.probe.taps.lock().unwrap().clone();
    assert_eq!(taps.len(), 2);
    assert_ne!(taps[0], taps[1]);
    // A third machine fails (same address): the two keep running with their TAPs and addresses.
    let error = f
        .start_with(start_on("c", static_on("br0", address, gateway, &[])))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    // And a boot failure of a fourth, after its own TAP exists, touches nobody else's.
    *f.probe.boot_failure.lock().unwrap() = Some(false);
    assert!(f.start_with(start_on("d", dhcp("br0"))).await.is_err());
    for machine in [&a, &b] {
        assert_eq!(
            f.state(&machine.machine_id).await,
            MachineState::Running as i32
        );
    }
    assert!(tap_is_open(&taps[0]) && tap_is_open(&taps[1]));
    assert_eq!(held(&f), 1);
}

#[tokio::test]
async fn a_fork_takes_its_address_from_the_request_and_releases_it_with_the_child() {
    let f = networked(&["br0"], Some("br0"), false);
    let (address, gateway) = STATIC_A;
    let source = f.start("src", "").await.unwrap();
    let child = f
        .fork_with(wire::ForkMachineRequest {
            request_id: "f1".into(),
            source: source.machine_id.clone(),
            network: Some(static_on("br0", address, gateway, &[])),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(child.mac.len(), 17);
    let conflict = f
        .fork_with(wire::ForkMachineRequest {
            request_id: "f2".into(),
            source: source.machine_id.clone(),
            network: Some(static_on("br0", address, gateway, &[])),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), Code::FailedPrecondition);
    assert_eq!(held(&f), 1);
    f.stop(&child.machine_id).await.unwrap();
    assert_eq!(held(&f), 0);
}

#[tokio::test]
async fn three_concurrent_forks_each_get_their_own_mac_address_and_identity_reset() {
    let f = networked(&["br0"], Some("br0"), true);
    let source = f.start("src", "").await.unwrap().machine_id;
    let fork = |id: &str, network: wire::BridgeNetwork| {
        f.fork_with(wire::ForkMachineRequest {
            request_id: id.into(),
            source: source.clone(),
            network: Some(network),
            ..Default::default()
        })
    };
    let (a, b, c) = tokio::join!(
        fork("fa", dhcp("br0")),
        fork(
            "fb",
            static_on("br0", "192.168.50.10/24", "192.168.50.1", &[])
        ),
        fork(
            "fc",
            static_on("br0", "192.168.50.11/24", "192.168.50.1", &[])
        ),
    );
    let children = [a.unwrap(), b.unwrap(), c.unwrap()];
    let macs: std::collections::BTreeSet<_> = children.iter().map(|c| c.mac.clone()).collect();
    assert!(
        macs.len() == 3 && macs.iter().all(|mac| mac.len() == 17),
        "{macs:?}"
    );
    // The guest of each child was told to configure the NIC of its own MAC.
    let configured: std::collections::BTreeSet<_> = f
        .probe
        .lan
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.mac.clone())
        .collect();
    assert_eq!(configured, macs);
    // Each child's first boot reset the machine ID and the SSH host keys before its network.
    let resets = f
        .probe
        .commands
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.contains("/etc/machine-id") && line.contains("ssh_host_"))
        .count();
    assert_eq!(resets, 3);
    // Only the static addresses are held by the host.
    assert_eq!(held(&f), 2);
}

#[tokio::test]
async fn negotiate_reports_the_default_bridge_and_whether_nat_is_offered() {
    let f = networked(&["br0", "br1"], Some("br1"), true);
    let report = MachinesService::negotiate_capabilities(
        &f.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert_eq!(report.default_bridge, "br1");
    assert!(report.nat_network && report.bridge_network);
    let plain = fixture(&["br0"], 1);
    let report = MachinesService::negotiate_capabilities(
        &plain.service,
        Request::new(wire::NegotiateCapabilitiesRequest {}),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(report.default_bridge.is_empty() && !report.nat_network);
}

fn on_bridge(request_id: &str, network: wire::BridgeNetwork) -> wire::CreateMachineRequest {
    wire::CreateMachineRequest {
        request_id: request_id.into(),
        network: Some(network),
        ..request()
    }
}

async fn inspect(f: &Fixture, id: &str) -> wire::Machine {
    MachinesService::get_machine(&f.service, Request::new(machine_ref(id)))
        .await
        .unwrap()
        .into_inner()
}

fn status_of_machine(machine: &wire::Machine) -> &wire::NetworkStatus {
    machine
        .network
        .as_ref()
        .expect("a machine with a network reports it")
}

use wire::network_status::State as Net;

#[tokio::test]
async fn a_start_sends_the_plan_and_returns_what_the_guest_confirmed() {
    let f = networked(&["br0"], None, true);
    let dhcp_machine = f.start_with(on_bridge("a", dhcp("br0"))).await.unwrap();
    let network = status_of_machine(&dhcp_machine);
    assert_eq!(network.state, Net::Configured as i32);
    assert_eq!(
        (
            network.mode.as_str(),
            network.address.as_str(),
            network.prefix
        ),
        ("dhcp", "192.168.77.20", 24)
    );
    assert_eq!(
        (network.gateway.as_str(), network.dns.as_slice()),
        ("192.168.77.1", ["192.168.77.1".to_owned()].as_slice())
    );
    assert_eq!(network.mac, dhcp_machine.mac);
    assert!(network.observe_time.is_some_and(|at| at.seconds > 0));
    let sent = f.probe.lan.requests.lock().unwrap().clone();
    assert_eq!(sent[0].mac, dhcp_machine.mac);
    assert!(matches!(
        sent[0].addressing,
        Some(nestlet_protocol::v3::configure_lan_request::Addressing::Dhcp(_))
    ));

    let fixed = f
        .start_with(on_bridge(
            "b",
            static_on("br0", "192.168.77.30/24", "192.168.77.1", &["192.168.77.1"]),
        ))
        .await
        .unwrap();
    assert_eq!(status_of_machine(&fixed).mode, "static");
    let sent = f.probe.lan.requests.lock().unwrap().clone();
    match &sent[1].addressing {
        Some(nestlet_protocol::v3::configure_lan_request::Addressing::StaticIpv4(plan)) => {
            assert_eq!(plan.address, "192.168.77.30/24");
            assert_eq!(plan.gateway, "192.168.77.1");
            assert_eq!(plan.dns, ["192.168.77.1"]);
        }
        other => panic!("static plan expected, got {other:?}"),
    }

    let nat = f
        .start_with(wire::CreateMachineRequest {
            request_id: "c".into(),
            nat: Some(wire::NatNetwork {}),
            ..request()
        })
        .await
        .unwrap();
    assert_eq!(status_of_machine(&nat).mode, "nat");
    assert_eq!(status_of_machine(&nat).mac, nestlet_vmm::USER_NETWORK_MAC);
    assert_eq!(nat.mac, nestlet_vmm::USER_NETWORK_MAC);
    let stopped = f.stop(&nat.machine_id).await.unwrap();
    assert_eq!(
        status_of_machine(&stopped).mac,
        nestlet_vmm::USER_NETWORK_MAC
    );
    let destroyed = f.destroy(&nat.machine_id).await.unwrap();
    assert_eq!(
        status_of_machine(&destroyed).mac,
        nestlet_vmm::USER_NETWORK_MAC
    );
    assert!(inspect(&f, &fixed.machine_id).await.network.is_some());
    let none = f
        .start_with(wire::CreateMachineRequest {
            request_id: "d".into(),
            ..request()
        })
        .await
        .unwrap();
    assert!(none.network.is_none());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_start_whose_network_never_comes_up_fails_within_the_bound_and_releases_everything() {
    let f = networked(&["br0"], None, false);
    f.probe.lan.say(Guest::Configuring, "", "no lease");
    let begun = Instant::now();
    let error = f
        .start_with(wire::CreateMachineRequest {
            network_timeout_ms: 500,
            ..on_bridge(
                "a",
                static_on("br0", "192.168.77.30/24", "192.168.77.1", &[]),
            )
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::DeadlineExceeded);
    assert_eq!(error.message(), "no lease");
    assert_reason(&error, "network_timeout", &[]);
    assert!(
        begun.elapsed() < Duration::from_secs(3),
        "{:?}",
        begun.elapsed()
    );
    // Nothing is left: no VM, no TAP, no reserved address, no machine.
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    let taps = f.probe.taps.lock().unwrap().clone();
    assert!(taps.iter().all(|tap| tap_closed(tap)));
    assert_eq!(held(&f), 0);
    // The address and the name are free again, and nothing was substituted.
    f.probe.lan.say(Guest::Configured, "192.168.77.30", "");
    let again = f
        .start_with(on_bridge(
            "b",
            static_on("br0", "192.168.77.30/24", "192.168.77.1", &[]),
        ))
        .await
        .unwrap();
    assert_eq!(status_of_machine(&again).address, "192.168.77.30");
}

#[tokio::test]
async fn a_duplicate_address_fails_the_start_at_once_and_leaves_the_first_machine_alone() {
    let f = networked(&["br0"], None, false);
    f.probe.lan.say(Guest::Configured, "192.168.77.30", "");
    let first = f
        .start_with(on_bridge(
            "a",
            static_on("br0", "192.168.77.30/24", "192.168.77.1", &[]),
        ))
        .await
        .unwrap();
    f.probe.lan.say(Guest::Failed, "", "duplicate address");
    let begun = Instant::now();
    let error = f.start_with(on_bridge("b", dhcp("br0"))).await.unwrap_err();
    assert_eq!(error.code(), Code::DeadlineExceeded);
    assert_eq!(error.message(), "duplicate address");
    assert_reason(&error, "network_timeout", &[]);
    assert!(begun.elapsed() < Duration::from_secs(1));
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    f.probe.lan.say(Guest::Configured, "192.168.77.30", "");
    let still = inspect(&f, &first.machine_id).await;
    assert_eq!(still.state, wire::MachineState::Running as i32);
    assert_eq!(status_of_machine(&still).address, "192.168.77.30");
    assert_eq!(held(&f), 1);
}

#[tokio::test]
async fn an_agent_without_lan_networking_is_refused_for_a_bridge_and_unobserved_under_nat() {
    let f = networked(&["br0"], None, true);
    f.probe.lan.old_agent.store(true, Ordering::SeqCst);
    let error = f.start_with(on_bridge("a", dhcp("br0"))).await.unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    assert!(
        error.message().contains("rebuild the system disk"),
        "{error}"
    );
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    assert!(f.probe.lan.requests.lock().unwrap().is_empty());
    // NAT has always worked without the agent's help: nothing to wait for, nothing claimed.
    let nat = f
        .start_with(wire::CreateMachineRequest {
            request_id: "b".into(),
            nat: Some(wire::NatNetwork {}),
            ..request()
        })
        .await
        .unwrap();
    let network = status_of_machine(&nat);
    assert_eq!(network.state, Net::Unknown as i32);
    assert!(network.address.is_empty() && network.detail.contains("rebuild"));
}

#[tokio::test]
async fn a_read_reports_the_guest_now_and_never_an_old_address() {
    let f = networked(&["br0"], None, false);
    let machine = f.start_with(on_bridge("a", dhcp("br0"))).await.unwrap();
    let id = machine.machine_id.clone();
    // A lease change shows on the next read.
    f.probe.lan.say(Guest::Configured, "192.168.77.99", "");
    assert_eq!(
        status_of_machine(&inspect(&f, &id).await).address,
        "192.168.77.99"
    );
    // A lost lease is LOST with no address, with the guest's reason.
    f.probe.lan.say(Guest::Lost, "", "no lease");
    let lost = inspect(&f, &id).await;
    let network = status_of_machine(&lost);
    assert_eq!(network.state, Net::Lost as i32);
    assert!(network.address.is_empty() && network.gateway.is_empty() && network.dns.is_empty());
    assert_eq!(network.detail, "no lease");
    // A guest that cannot be asked is UNKNOWN, not what it last said.
    f.probe.lan.say(Guest::Configured, "192.168.77.99", "");
    f.probe.lan.unreachable.store(true, Ordering::SeqCst);
    let unknown = inspect(&f, &id).await;
    let network = status_of_machine(&unknown);
    assert_eq!(network.state, Net::Unknown as i32);
    assert!(network.address.is_empty() && network.detail.contains("cannot be asked"));
    // A stopped machine cannot be asked either.
    f.probe.lan.unreachable.store(false, Ordering::SeqCst);
    let stopped = f.stop(&id).await.unwrap();
    let network = status_of_machine(&stopped);
    assert_eq!(network.state, Net::Unknown as i32);
    assert!(network.address.is_empty());
    assert_eq!(network.mac, machine.mac, "the MAC is always known");
}

#[tokio::test]
async fn a_restart_applies_the_same_network_again_and_cleans_up_when_it_does_not_come_up() {
    let f = networked(&["br0"], None, false);
    f.probe.lan.say(Guest::Configured, "192.168.77.30", "");
    let machine = f
        .start_with(on_bridge(
            "a",
            static_on("br0", "192.168.77.30/24", "192.168.77.1", &[]),
        ))
        .await
        .unwrap();
    let id = machine.machine_id.clone();
    let attempts = AtomicUsize::new(0);
    let restart = || {
        MachinesService::restart_machine(
            &f.service,
            Request::new(wire::RestartMachineRequest {
                machine_id: id.clone(),
                start_timeout_ms: 0,
                request_id: format!("restart-{}", attempts.fetch_add(1, Ordering::SeqCst)),
            }),
        )
    };
    f.stop(&id).await.unwrap();
    assert_eq!(held(&f), 0, "a stopped machine gives its address up");
    // Another machine takes the address meanwhile: the restart is refused, nothing boots.
    let taker = f
        .start_with(on_bridge(
            "b",
            static_on("br0", "192.168.77.30/24", "192.168.77.1", &[]),
        ))
        .await
        .unwrap();
    assert_eq!(
        restart().await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    f.destroy(&taker.machine_id).await.unwrap();
    // Free again: the restart sends the same configuration, with the same MAC.
    let again = restart().await.unwrap().into_inner();
    let network = status_of_machine(&again);
    assert_eq!(
        (network.state, network.address.as_str()),
        (Net::Configured as i32, "192.168.77.30")
    );
    assert_eq!(again.mac, machine.mac);
    let sent = f.probe.lan.requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    assert_eq!(
        (&sent[0].mac, &sent[0].addressing),
        (&sent[2].mac, &sent[2].addressing)
    );
    assert_eq!(held(&f), 1);
    // A guest whose network does not come up is shut down again and stays restartable.
    f.stop(&id).await.unwrap();
    f.probe.lan.say(Guest::Failed, "", "duplicate address");
    let error = restart().await.unwrap_err();
    assert_eq!(error.code(), Code::DeadlineExceeded);
    assert_eq!(error.message(), "duplicate address");
    assert_reason(&error, "network_timeout", &[]);
    assert_eq!(
        inspect(&f, &id).await.state,
        wire::MachineState::Stopped as i32
    );
    assert_eq!(held(&f), 0);
    f.probe.lan.say(Guest::Configured, "192.168.77.30", "");
    assert_eq!(
        restart().await.unwrap().into_inner().state,
        wire::MachineState::Running as i32
    );
}

#[test]
fn every_status_the_host_maps_carries_a_known_reason() {
    // Every gRPC class and every kind of io error a handler can map has a reason of its own
    // kind, and the details name nothing but that: no message text, no metadata.
    for number in 1..=16 {
        let code = Code::from(number);
        let status = reason::status(code, reason::generic(code), "text", &[]);
        let (name, metadata) = reason_and_metadata(&status);
        assert_ne!(name, "unspecified", "{code:?}");
        assert!(metadata.is_empty());
    }
    use io::ErrorKind::*;
    for kind in [
        NotFound,
        InvalidInput,
        AlreadyExists,
        TimedOut,
        PermissionDenied,
        Interrupted,
        WouldBlock,
        InvalidData,
        ResourceBusy,
        Unsupported,
        StorageFull,
        FileTooLarge,
        ConnectionAborted,
        BrokenPipe,
        UnexpectedEof,
        Other,
    ] {
        let status = status_of(io::Error::new(kind, "the guest said /root/.ssh/id_rsa"));
        let (name, metadata) = reason_and_metadata(&status);
        assert_ne!(name, "unspecified", "{kind:?}");
        assert!(metadata.is_empty(), "{kind:?}");
    }
}

#[test]
fn reasons_are_unique_prefixed_lowercase_names() {
    let mut seen = std::collections::BTreeSet::new();
    for number in 1.. {
        let Ok(reason) = ErrorReason::try_from(number) else {
            if number > 64 {
                break;
            }
            continue;
        };
        let name = reason::name(reason);
        assert!(!name.starts_with("error_reason"), "{name}");
        assert_eq!(name, name.to_ascii_lowercase());
        assert!(seen.insert(name), "{reason:?}");
    }
    assert!(seen.contains("volume_in_use"));
}

#[test]
fn file_failures_have_their_own_reasons() {
    use io::ErrorKind::*;
    for (kind, code, name) in [
        (NotFound, Code::NotFound, "file_not_found"),
        (PermissionDenied, Code::PermissionDenied, "path_escape"),
        (FileTooLarge, Code::ResourceExhausted, "file_too_large"),
    ] {
        let status = files::file_status(io::Error::new(kind, "/etc/shadow"));
        assert_eq!(status.code(), code);
        assert_reason(&status, name, &[]);
    }
    assert_reason(
        &files::file_status(io::Error::new(TimedOut, "slow")),
        "deadline_exceeded",
        &[],
    );
}

#[tokio::test]
async fn pull_failures_name_the_registry_and_never_a_credential() {
    let dir = tempfile::tempdir().unwrap();
    let limits = PullLimits { max_bytes: 1 << 20 };
    // A registry the policy does not list.
    let registries = Registries::new(&[]).unwrap();
    let reference = Reference::parse("registry.example/app:1").unwrap();
    let error = pull_layout(&registries, &reference, None, dir.path(), limits)
        .await
        .unwrap_err();
    let status = pull_status(error, &reference.registry, "registry.example/app:1");
    assert_eq!(status.code(), Code::PermissionDenied);
    assert_reason(
        &status,
        "registry_not_permitted",
        &[("registry", "registry.example")],
    );
    // What a registry said never leaves as a detail: only its name and the caller's reference do.
    for (kind, name) in [
        (io::ErrorKind::PermissionDenied, "registry_denied"),
        (io::ErrorKind::NotFound, "image_not_found_in_registry"),
    ] {
        let error = io::Error::new(kind, "Bearer token=hunter2 at /etc/nestlet/password");
        assert_reason(
            &pull_status(error, "registry.example", "registry.example/app:1"),
            name,
            &[
                ("registry", "registry.example"),
                ("image", "registry.example/app:1"),
            ],
        );
    }
}

#[test]
fn a_failed_cleanup_adds_to_the_original_failure_and_keeps_its_reason() {
    let f = fixture(&[], 4);
    let instance = FakeInstance::boxed(
        &FakeRuntime(f.probe.clone(), f.store.clone()),
        &f.store,
        None,
    );
    f.probe.stop_fails.store(true, Ordering::SeqCst);
    let original = reason::status(
        Code::FailedPrecondition,
        ErrorReason::VolumeInUse,
        "volume in use: data",
        &[("volume", "data")],
    );
    let failed = abandon(instance, original);
    assert!(failed.retained.is_some(), "the machine is kept");
    assert_eq!(failed.status.code(), Code::FailedPrecondition);
    assert!(failed.status.message().contains("volume in use: data"));
    assert!(failed.status.message().contains("qemu did not exit"));
    assert_reason(
        &failed.status,
        "volume_in_use",
        &[("volume", "data"), ("cleanup", "failed")],
    );
}

#[test]
fn transport_statuses_get_a_reason_and_handler_statuses_keep_theirs() {
    // What a broken or malformed request stream reports (tonic's own statuses).
    let stream = reason::ensure(Status::cancelled("client went away"));
    assert_eq!(stream.code(), Code::Cancelled);
    assert_reason(&stream, "cancelled", &[]);
    let handled = reason::status(
        Code::FailedPrecondition,
        ErrorReason::VolumeInUse,
        "x",
        &[("volume", "v")],
    );
    assert_reason(
        &reason::ensure(handled),
        "volume_in_use",
        &[("volume", "v")],
    );
}

#[test]
fn only_a_typed_attach_failure_is_network_unavailable() {
    let typed = boot_status("launch QEMU: cannot attach the network: x".into(), true);
    assert_eq!(typed.code(), Code::FailedPrecondition);
    assert_reason(&typed, "network_unavailable", &[]);
    // The words alone, from anything else, are an internal failure.
    let forged = boot_status("cannot attach the network: forged".into(), false);
    assert_eq!(forged.code(), Code::Internal);
    assert_reason(&forged, "internal", &[]);
    let error = nestlet_vmm::tap::attach_error(io::ErrorKind::NotFound, "no such interface");
    assert!(nestlet_vmm::tap::is_attach_error(&error));
    assert!(!nestlet_vmm::tap::is_attach_error(&io::Error::other(
        "cannot attach the network: forged"
    )));
}

#[path = "host_grpc_machine_process.rs"]
mod process_tests;

#[path = "host_grpc_machine_workload.rs"]
mod workload_tests;

#[path = "host_grpc_autopull.rs"]
mod autopull;

/// A request made by the user `uid`, as the host sees one from its socket.
fn by<T>(uid: u32, message: T) -> Request<T> {
    let mut request = Request::new(message);
    request.extensions_mut().insert(Caller(uid));
    request
}

impl Fixture {
    async fn start_as(
        &self,
        uid: u32,
        request_id: &str,
        name: &str,
    ) -> Result<wire::Machine, Status> {
        self.service
            .create_machine(by(
                uid,
                wire::CreateMachineRequest {
                    request_id: request_id.into(),
                    name: name.into(),
                    ..request()
                },
            ))
            .await
            .map(Response::into_inner)
    }

    async fn machines_of(&self, uid: u32) -> Vec<String> {
        self.service
            .list_machines(by(uid, wire::ListMachinesRequest::default()))
            .await
            .unwrap()
            .into_inner()
            .machines
            .into_iter()
            .map(|machine| machine.machine_id)
            .collect()
    }
}

#[tokio::test]
async fn direct_and_grpc_operations_share_state_errors_and_caller_scope() {
    let f = fixture(&[], 4);
    let create = wire::CreateMachineRequest {
        request_id: "shared".into(),
        name: "web".into(),
        ..request()
    };
    let created = f
        .service
        .op_create_machine(Caller(1000), create.clone())
        .await
        .unwrap()
        .into_inner();
    let grpc = MachinesService::create_machine(&f.service, by(1000, create))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(created.machine_id, grpc.machine_id);
    assert_eq!(created.state, MachineState::Running as i32);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 1);

    for uid in [1000, 1001] {
        let local = f
            .service
            .op_list_machines(Caller(uid), wire::ListMachinesRequest::default())
            .await
            .unwrap()
            .into_inner();
        let grpc = MachinesService::list_machines(
            &f.service,
            by(uid, wire::ListMachinesRequest::default()),
        )
        .await
        .unwrap()
        .into_inner();
        let ids = |response: wire::ListMachinesResponse| {
            response
                .machines
                .into_iter()
                .map(|machine| machine.machine_id)
                .collect::<Vec<_>>()
        };
        let local_ids = ids(local);
        assert_eq!(local_ids, ids(grpc));
        assert_eq!(
            local_ids,
            if uid == 1000 {
                vec![created.machine_id.clone()]
            } else {
                vec![]
            }
        );
    }

    for (uid, id) in [(1001, created.machine_id.as_str()), (1000, "missing")] {
        let local_error = f
            .service
            .op_get_machine(Caller(uid), machine_ref(id))
            .await
            .unwrap_err();
        let grpc_error = MachinesService::get_machine(&f.service, by(uid, machine_ref(id)))
            .await
            .unwrap_err();
        assert_eq!(local_error.code(), Code::NotFound);
        assert_eq!(local_error.code(), grpc_error.code());
        assert_eq!(local_error.message(), grpc_error.message());
        assert_eq!(local_error.details(), grpc_error.details());
    }
}

#[tokio::test]
async fn direct_and_grpc_owner_streams_share_ownership_and_changes() {
    let f = fixture(&[], 4);
    let machine = f.start_as(1000, "stream", "web").await.unwrap();
    let id = &machine.machine_id;

    let local_error = f
        .service
        .op_own_machine(Caller(1001), machine_ref(id))
        .await
        .err()
        .unwrap();
    let grpc_error = MachinesService::own_machine(&f.service, by(1001, machine_ref(id)))
        .await
        .err()
        .unwrap();
    assert_eq!(local_error.code(), Code::NotFound);
    assert_eq!(local_error.code(), grpc_error.code());
    assert_eq!(local_error.message(), grpc_error.message());
    assert_eq!(local_error.details(), grpc_error.details());

    let mut local = f
        .service
        .op_own_machine(Caller(1000), machine_ref(id))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        next_state(&mut local).await.unwrap().unwrap(),
        MachineState::Running as i32
    );
    let mut grpc = MachinesService::own_machine(&f.service, by(1000, machine_ref(id)))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        next_state(&mut grpc).await.unwrap().unwrap(),
        MachineState::Running as i32
    );
    assert_eq!(
        next_state(&mut local).await.unwrap().unwrap_err().code(),
        Code::Aborted
    );
    MachinesService::stop_machine(&f.service, by(1000, machine_ref(id)))
        .await
        .unwrap();
    assert_eq!(
        next_state(&mut grpc).await.unwrap().unwrap(),
        MachineState::Stopped as i32
    );
}

#[tokio::test]
async fn a_machine_is_unknown_to_every_user_but_its_creator() {
    let f = fixture(&[], 4);
    let mine = f.start_as(1000, "r1", "web").await.unwrap();
    let id = mine.machine_id.clone();
    assert_eq!(f.machines_of(1000).await, std::slice::from_ref(&id));
    assert!(f.machines_of(1001).await.is_empty());

    // The same answer as for an ID that never existed, from every call that names a machine.
    let never = f
        .service
        .get_machine(by(
            1000,
            wire::GetMachineRequest {
                machine_id: "nope".into(),
            },
        ))
        .await
        .unwrap_err();
    let other = by(
        1001,
        wire::GetMachineRequest {
            machine_id: id.clone(),
        },
    );
    let error = f.service.get_machine(other).await.unwrap_err();
    assert_eq!(
        (error.code(), error.message()),
        (never.code(), never.message())
    );
    let direct = f
        .service
        .op_get_machine(
            Caller(1001),
            wire::GetMachineRequest {
                machine_id: id.clone(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        (direct.code(), direct.message()),
        (error.code(), error.message())
    );
    for result in [
        f.service
            .stop_machine(by(
                1001,
                wire::StopMachineRequest {
                    machine_id: id.clone(),
                },
            ))
            .await
            .map(|_| ()),
        f.service
            .delete_machine(by(
                1001,
                wire::DeleteMachineRequest {
                    machine_id: id.clone(),
                },
            ))
            .await
            .map(|_| ()),
        f.service
            .exec_machine_command(by(
                1001,
                wire::ExecMachineCommandRequest {
                    machine_id: id.clone(),
                    ..argv(&["true"])
                },
            ))
            .await
            .map(|_| ()),
    ] {
        assert_eq!(result.unwrap_err().code(), Code::NotFound);
    }
    assert_eq!(f.machines_of(1000).await, std::slice::from_ref(&id));

    // Names and request IDs are the user's own: the same ones create a second machine.
    let theirs = f.start_as(1001, "r1", "web").await.unwrap();
    assert_ne!(theirs.machine_id, id);
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 2);
    assert_eq!(f.machines_of(1001).await, [theirs.machine_id]);
    assert_eq!(
        f.start_as(1001, "r2", "web").await.unwrap_err().code(),
        Code::AlreadyExists
    );
}

#[tokio::test]
async fn a_user_cannot_hold_more_machines_than_the_per_user_limit() {
    let f = fixture(&[], 4);
    let f = Fixture {
        service: f.service.with_user_machine_limit(Some(1)),
        ..f
    };
    f.start_as(1000, "r1", "").await.unwrap();
    let error = f.start_as(1000, "r2", "").await.unwrap_err();
    assert_eq!(error.code(), Code::ResourceExhausted, "{error}");
    f.start_as(1001, "r1", "").await.unwrap();
}

#[tokio::test]
async fn a_disk_a_user_sealed_is_unknown_to_others() {
    let f = fixture(&[], 4);
    f.service
        .inner()
        .unwrap()
        .store
        .set_owner("base", 1000)
        .unwrap();
    let get = |uid| {
        by(
            uid,
            wire::GetDiskRequest {
                disk_id: "base".into(),
            },
        )
    };
    assert!(f.service.get_disk(get(1000)).await.is_ok());
    assert_eq!(
        f.service.get_disk(get(1001)).await.unwrap_err().code(),
        Code::NotFound
    );
    assert_eq!(
        f.start_as(1001, "r1", "").await.unwrap_err().code(),
        Code::NotFound
    );
    f.start_as(1000, "r1", "").await.unwrap();
}
