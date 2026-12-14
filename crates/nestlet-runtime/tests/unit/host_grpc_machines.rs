use super::*;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tonic::Code;

#[derive(Default)]
struct Probe {
    boots: AtomicUsize,
    live: AtomicUsize,
    /// `Some(retain)` makes the next boot fail, keeping the machine when `retain`.
    boot_failure: Mutex<Option<bool>>,
    stop_fails: AtomicBool,
    seal_fails: AtomicBool,
    parents: Mutex<Vec<String>>,
    /// Guest commands run so far, joined by spaces.
    commands: Mutex<Vec<String>>,
    /// Guest commands containing this text exit with code 1.
    failing: Mutex<Option<&'static str>>,
    no_capture: AtomicBool,
    captures: AtomicUsize,
    view_boots: AtomicUsize,
    /// `Some((n, retain))` makes the n-th boot from a view (from 0) fail.
    view_boot_failure: Mutex<Option<(usize, bool)>>,
    /// Bridges and sizes the views were booted with.
    view_boot_args: Mutex<Vec<(MachineResources, bool)>>,
}

struct FakeRuntime(Arc<Probe>, PathBuf);

/// `layer` is what a capture links; `last` is the newest view of its chain.
struct FakeInstance {
    probe: Arc<Probe>,
    layer: PathBuf,
    root: PathBuf,
    last: Option<Arc<FrozenDisk>>,
}

impl FakeInstance {
    fn boxed(
        runtime: &FakeRuntime,
        layer: &Path,
        last: Option<Arc<FrozenDisk>>,
    ) -> Box<dyn Instance> {
        runtime.0.live.fetch_add(1, Ordering::SeqCst);
        Box::new(Self {
            probe: runtime.0.clone(),
            layer: layer.to_owned(),
            root: runtime.1.clone(),
            last,
        })
    }
}

impl Drop for FakeInstance {
    fn drop(&mut self) {
        self.probe.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Runtime for FakeRuntime {
    fn boot(
        &self,
        disk: &Path,
        _: MachineResources,
        _: Option<BridgeAttachment>,
        _: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.0.boots.fetch_add(1, Ordering::SeqCst);
        let failure = self.0.boot_failure.lock().unwrap().take();
        match failure {
            None => Ok(FakeInstance::boxed(self, disk, None)),
            Some(retain) => Err(BootFailure {
                message: "boot failed".into(),
                retained: retain.then(|| FakeInstance::boxed(self, disk, None)),
            }),
        }
    }

    fn live_disk_capture(&self) -> bool {
        !self.0.no_capture.load(Ordering::SeqCst)
    }

    fn boot_view(
        &self,
        view: Arc<FrozenDisk>,
        resources: MachineResources,
        bridge: Option<BridgeAttachment>,
        _: Duration,
    ) -> Result<Box<dyn Instance>, BootFailure> {
        self.0.boots.fetch_add(1, Ordering::SeqCst);
        self.0
            .view_boot_args
            .lock()
            .unwrap()
            .push((resources, bridge.is_some()));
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
            }),
        }
    }
}

impl Instance for FakeInstance {
    fn exec(&self, argv: Vec<String>, _: Duration, max_output: usize) -> io::Result<Execution> {
        let mut stdout = Capture::new(max_output);
        let line = argv.join(" ");
        stdout.push(line.as_bytes());
        self.probe.commands.lock().unwrap().push(line.clone());
        let failing = *self.probe.failing.lock().unwrap();
        let code = match line {
            _ if failing.is_some_and(|text| line.contains(text)) => 1,
            _ if line == "sync" || line.contains("machine-id") => 0,
            _ => argv.len() as i32,
        };
        Ok(Execution {
            status: ExitStatus::Code(code),
            stdout,
            stderr: Capture::new(max_output),
        })
    }

    fn shutdown(&mut self, _: Duration) -> io::Result<()> {
        Ok(())
    }

    fn seal(
        &mut self,
        store: &SystemDiskStore,
        id: &str,
        parent: &str,
        _: Duration,
    ) -> io::Result<DiskManifest> {
        self.probe.parents.lock().unwrap().push(parent.to_owned());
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

    fn freeze_stopped(&mut self) -> io::Result<Arc<FrozenDisk>> {
        let view = FrozenDisk::link(&self.root, &self.layer, self.last.take())?;
        self.last = Some(view.clone());
        Ok(view)
    }

    fn stop(&mut self) -> io::Result<()> {
        match self.probe.stop_fails.load(Ordering::SeqCst) {
            true => Err(io::Error::other("qemu did not exit")),
            false => Ok(()),
        }
    }

    fn running(&mut self) -> bool {
        self.probe.seal_fails.load(Ordering::SeqCst)
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: PathBuf,
    probe: Arc<Probe>,
    service: Service,
}

fn fixture(bridges: &[&str], max_machines: usize) -> Fixture {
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
    let service = Service::new(
        Box::new(runtime),
        SystemDiskStore::open(&root).unwrap(),
        bridges.iter().map(|b| (*b).to_owned()).collect(),
        max_machines,
    );
    Fixture {
        _dir: dir,
        store: root,
        probe,
        service,
    }
}

impl Fixture {
    async fn start(&self, request_id: &str, name: &str) -> Result<wire::Machine, Status> {
        self.start_with(wire::StartRequest {
            request_id: request_id.into(),
            name: name.into(),
            ..request()
        })
        .await
    }

    async fn start_with(&self, request: wire::StartRequest) -> Result<wire::Machine, Status> {
        Machines::start(&self.service, Request::new(request))
            .await
            .map(Response::into_inner)
    }

    async fn fork(
        &self,
        request_id: &str,
        source: &str,
        name: &str,
    ) -> Result<wire::Machine, Status> {
        self.fork_with(wire::ForkRequest {
            request_id: request_id.into(),
            source: source.into(),
            name: name.into(),
            ..Default::default()
        })
        .await
    }

    async fn fork_with(&self, request: wire::ForkRequest) -> Result<wire::Machine, Status> {
        Machines::fork(&self.service, Request::new(request))
            .await
            .map(Response::into_inner)
    }

    /// Frozen views whose names still exist.
    fn views(&self) -> usize {
        fs::read_dir(self.store.join("captures")).map_or(0, |entries| entries.count())
    }

    async fn state(&self, id: &str) -> i32 {
        Machines::inspect(&self.service, Request::new(machine_ref(id)))
            .await
            .unwrap()
            .into_inner()
            .state
    }

    async fn destroy(&self, id: &str) -> Result<wire::Machine, Status> {
        Machines::destroy(&self.service, Request::new(machine_ref(id)))
            .await
            .map(Response::into_inner)
    }

    async fn stop(&self, id: &str) -> Result<wire::Machine, Status> {
        Machines::stop(&self.service, Request::new(machine_ref(id)))
            .await
            .map(Response::into_inner)
    }

    async fn exec(&self, request: wire::ExecRequest) -> Result<wire::ExecResult, Status> {
        Machines::exec(&self.service, Request::new(request))
            .await
            .map(Response::into_inner)
    }

    async fn seal(&self, id: &str, disk_id: &str) -> Result<wire::Disk, Status> {
        Machines::seal(
            &self.service,
            Request::new(wire::SealRequest {
                machine_id: id.into(),
                disk_id: disk_id.into(),
                timeout_ms: 0,
            }),
        )
        .await
        .map(Response::into_inner)
    }

    /// Whether `base` is still pinned: removal takes an exclusive lock on its file.
    fn base_is_pinned(&self) -> bool {
        let file = fs::File::open(self.store.join("disks/base.qcow2")).unwrap();
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err()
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

fn machine_ref(id: &str) -> wire::MachineRef {
    wire::MachineRef {
        machine_id: id.into(),
    }
}

fn request() -> wire::StartRequest {
    wire::StartRequest {
        request_id: "r1".into(),
        name: String::new(),
        disk_id: "base".into(),
        cpus: 2,
        memory_mib: 512,
        network: None,
        start_timeout_ms: 0,
    }
}

fn argv(args: &[&str]) -> wire::ExecRequest {
    wire::ExecRequest {
        argv: args.iter().map(|a| (*a).to_owned()).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_host_without_system_disks_answers_every_call_unimplemented() {
    let service = Service::unconfigured();
    let codes = [
        Machines::negotiate(&service, Request::new(wire::NegotiateRequest {}))
            .await
            .unwrap_err(),
        Machines::open_disk(&service, Request::new(wire::DiskRef::default()))
            .await
            .unwrap_err(),
        Machines::start(&service, Request::new(request()))
            .await
            .unwrap_err(),
        Machines::inspect(&service, Request::new(machine_ref("m")))
            .await
            .unwrap_err(),
        Machines::exec(&service, Request::new(argv(&["true"])))
            .await
            .unwrap_err(),
        Machines::stop(&service, Request::new(machine_ref("m")))
            .await
            .unwrap_err(),
        Machines::seal(&service, Request::new(wire::SealRequest::default()))
            .await
            .unwrap_err(),
        Machines::destroy(&service, Request::new(machine_ref("m")))
            .await
            .unwrap_err(),
        Machines::fork(&service, Request::new(wire::ForkRequest::default()))
            .await
            .unwrap_err(),
    ]
    .map(|status| status.code());
    assert_eq!(codes, [Code::Unimplemented; 9]);
}

#[tokio::test]
async fn negotiate_reports_the_approved_bridges() {
    let with = fixture(&["br0", "br1"], 1);
    let report = Machines::negotiate(&with.service, Request::new(wire::NegotiateRequest {}))
        .await
        .unwrap()
        .into_inner();
    assert!(report.system_disks && report.bridge_network);
    assert_eq!(report.bridges, ["br0", "br1"]);
    let without = fixture(&[], 1);
    let report = Machines::negotiate(&without.service, Request::new(wire::NegotiateRequest {}))
        .await
        .unwrap()
        .into_inner();
    assert!(report.system_disks && !report.bridge_network && report.bridges.is_empty());
}

#[tokio::test]
async fn open_disk_reports_the_generation_and_rejects_unknown_ones() {
    let f = fixture(&[], 1);
    let disk = Machines::open_disk(
        &f.service,
        Request::new(wire::DiskRef {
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
        let error = Machines::open_disk(
            &f.service,
            Request::new(wire::DiskRef { disk_id: id.into() }),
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
async fn start_validates_input_before_booting() {
    let f = fixture(&["br0"], 4);
    let bad = [
        wire::StartRequest {
            request_id: String::new(),
            ..request()
        },
        wire::StartRequest {
            disk_id: String::new(),
            ..request()
        },
        wire::StartRequest {
            cpus: 0,
            ..request()
        },
        wire::StartRequest {
            memory_mib: 0,
            ..request()
        },
        wire::StartRequest {
            name: "a\nb".into(),
            ..request()
        },
        wire::StartRequest {
            start_timeout_ms: u32::MAX,
            ..request()
        },
        wire::StartRequest {
            network: Some(wire::BridgeNetwork {
                bridge: "br9".into(),
            }),
            ..request()
        },
        wire::StartRequest {
            disk_id: "../base".into(),
            ..request()
        },
    ];
    for request in bad {
        let error = f.start_with(request.clone()).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{request:?}: {error}");
    }
    let missing = wire::StartRequest {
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
    let f = fixture(&["br0"], 4);
    let bridged = f
        .start_with(wire::StartRequest {
            network: Some(wire::BridgeNetwork {
                bridge: "br0".into(),
            }),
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
    let with = |request: wire::ExecRequest| wire::ExecRequest {
        machine_id: id.clone(),
        ..request
    };
    let run = f.exec(with(argv(&["echo", "hi"]))).await.unwrap();
    assert_eq!(run.outcome, Some(wire::exec_result::Outcome::Code(2)));
    assert_eq!(run.stdout, b"echo hi");
    let shell = f
        .exec(with(wire::ExecRequest {
            shell: "echo hi".into(),
            ..Default::default()
        }))
        .await
        .unwrap();
    assert_eq!(shell.stdout, b"/bin/sh -c echo hi");
    let capped = f
        .exec(with(wire::ExecRequest {
            max_output_bytes: 4,
            ..argv(&["echo", "hi"])
        }))
        .await
        .unwrap();
    assert_eq!(capped.stdout, b"echo");
    assert!(capped.stdout_truncated && !capped.stderr_truncated);
    for request in [
        wire::ExecRequest::default(),
        wire::ExecRequest {
            shell: "true".into(),
            ..argv(&["true"])
        },
        argv(&[""]),
        wire::ExecRequest {
            timeout_ms: u32::MAX,
            ..argv(&["true"])
        },
        wire::ExecRequest {
            max_output_bytes: u32::MAX,
            ..argv(&["true"])
        },
    ] {
        let error = f.exec(with(request)).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{error}");
    }
    let unknown = f
        .exec(wire::ExecRequest {
            machine_id: "nope".into(),
            ..argv(&["true"])
        })
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), Code::NotFound);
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
        .exec(wire::ExecRequest {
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
    let inspected = Machines::inspect(&f.service, Request::new(machine_ref(&id)))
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
    assert!(failed.cleanup_failure.contains("did not exit"));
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
    let machine = Machines::inspect(&f.service, Request::new(machine_ref(&id)))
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
    let machine = Machines::inspect(&f.service, Request::new(machine_ref(&id)))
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
        f.exec(wire::ExecRequest {
            machine_id: id.clone(),
            ..argv(&["true"])
        })
        .await
        .unwrap();
    }
    // Forking by ID, with overrides and a name of its own.
    let sized = f
        .fork_with(wire::ForkRequest {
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
    let f = fixture(&["br0"], 8);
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
        .start_with(wire::StartRequest {
            request_id: "r3".into(),
            name: "net".into(),
            network: Some(wire::BridgeNetwork {
                bridge: "br0".into(),
            }),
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
    let report = Machines::negotiate(&f.service, Request::new(wire::NegotiateRequest {}))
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
async fn a_fork_obeys_names_capacity_and_the_bridge_policy() {
    let f = fixture(&["br0"], 3);
    f.start("r1", "web").await.unwrap();
    assert_eq!(
        code_of(f.fork("f1", "web", "web").await),
        Code::AlreadyExists
    );
    let child = f
        .fork_with(wire::ForkRequest {
            request_id: "f2".into(),
            source: "web".into(),
            name: "kid".into(),
            network: Some(wire::BridgeNetwork {
                bridge: "br0".into(),
            }),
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
            f.fork_with(wire::ForkRequest {
                request_id: "f4".into(),
                source: "web".into(),
                network: Some(wire::BridgeNetwork {
                    bridge: "br9".into()
                }),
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
        f.fork_with(wire::ForkRequest {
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
        .fork_with(wire::ForkRequest {
            request_id: "f1".into(),
            source: "web".into(),
            name: "kid".into(),
            network: Some(wire::BridgeNetwork {
                bridge: "br0".into(),
            }),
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
