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
}

struct FakeRuntime(Arc<Probe>);
struct FakeInstance(Arc<Probe>, PathBuf);

impl FakeInstance {
    fn boxed(probe: &Arc<Probe>, source: &Path) -> Box<dyn Instance> {
        probe.live.fetch_add(1, Ordering::SeqCst);
        Box::new(Self(probe.clone(), source.to_owned()))
    }
}

impl Drop for FakeInstance {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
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
            None => Ok(FakeInstance::boxed(&self.0, disk)),
            Some(retain) => Err(BootFailure {
                message: "boot failed".into(),
                retained: retain.then(|| FakeInstance::boxed(&self.0, disk)),
            }),
        }
    }
}

impl Instance for FakeInstance {
    fn exec(&self, argv: Vec<String>, _: Duration, max_output: usize) -> io::Result<Execution> {
        let mut stdout = Capture::new(max_output);
        stdout.push(argv.join(" ").as_bytes());
        Ok(Execution {
            status: ExitStatus::Code(argv.len() as i32),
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
        self.0.parents.lock().unwrap().push(parent.to_owned());
        if self.0.seal_fails.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no power off"));
        }
        // The real seal publishes the overlay; the fake publishes a stand-in generation.
        store.import_base(id, "node", &self.1)
    }

    fn stop(&mut self) -> io::Result<()> {
        match self.0.stop_fails.load(Ordering::SeqCst) {
            true => Err(io::Error::other("qemu did not exit")),
            false => Ok(()),
        }
    }

    fn running(&mut self) -> bool {
        self.0.seal_fails.load(Ordering::SeqCst)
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
    let runtime = FakeRuntime(probe.clone());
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
    ]
    .map(|status| status.code());
    assert_eq!(codes, [Code::Unimplemented; 8]);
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
