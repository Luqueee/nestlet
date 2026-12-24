use super::*;
use nestlet_protocol::v3 as guest;

const WAIT: Duration = Duration::from_secs(5);
const W1: &str = "00000000-0000-4000-8000-000000000001";
const W2: &str = "00000000-0000-4000-8000-000000000002";

fn workload(machine: &str, request_id: &str, argv: &[&str]) -> wire::StartMachineWorkloadRequest {
    wire::StartMachineWorkloadRequest {
        request_id: request_id.into(),
        machine_id: machine.into(),
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        ..Default::default()
    }
}

async fn start_workload(
    f: &Fixture,
    request: wire::StartMachineWorkloadRequest,
) -> Result<wire::Machine, Status> {
    MachinesService::start_machine_workload(&f.service, Request::new(request))
        .await
        .map(Response::into_inner)
}

/// Starts a workload whose guest announces it at once, and returns the guest's side of it.
async fn running_workload(
    f: &Fixture,
    request: wire::StartMachineWorkloadRequest,
) -> (wire::Machine, GuestProcess) {
    let service = f.service.clone();
    let call = tokio::spawn(async move {
        MachinesService::start_machine_workload(&service, Request::new(request))
            .await
            .map(Response::into_inner)
    });
    let guest = loop {
        if let Some(process) = f.probe.guest_processes.lock().unwrap().pop() {
            break process;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    guest
        .events
        .send(Ok(guest::ProcessEvent {
            event: Some(guest::process_event::Event::Started(guest::Started {
                id: 1,
            })),
        }))
        .await
        .unwrap();
    (
        tokio::time::timeout(WAIT, call)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        guest,
    )
}

async fn exits(guest: &GuestProcess, code: i32) {
    use guest::process_event::Event;
    guest
        .events
        .send(Ok(guest::ProcessEvent {
            event: Some(Event::Stdout(b"secret output".to_vec())),
        }))
        .await
        .unwrap();
    guest
        .events
        .send(Ok(guest::ProcessEvent {
            event: Some(Event::Exited(guest::Exited {
                outcome: Some(guest::exited::Outcome::Code(code)),
            })),
        }))
        .await
        .unwrap();
}

async fn until(f: &Fixture, id: &str, done: impl Fn(&wire::Machine) -> bool) -> wire::Machine {
    for _ in 0..1000 {
        let machine = get(f, id).await;
        if done(&machine) {
            return machine;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the machine never reached the awaited state");
}

#[tokio::test]
async fn an_explicit_workload_runs_in_the_image_root_and_its_exit_is_retained() {
    let f = fixture(&[], 2);
    let (machine, _) = image_machine(&f).await;
    let id = machine.machine_id;
    // Booting runs nothing.
    assert!(get(&f, &id).await.workload.is_none());
    let request = wire::StartMachineWorkloadRequest {
        env: vec![wire::ProcessEnv {
            key: "A".into(),
            value: "b".into(),
        }],
        cwd: "/srv".into(),
        user: "app".into(),
        ..workload(&id, W1, &["/bin/app", "--serve"])
    };
    let (started, mut guest) = running_workload(&f, request.clone()).await;
    let status = started.workload.clone().unwrap();
    assert_eq!(status.state, wire::WorkloadState::Running as i32);
    let guest::run_input::Input::Start(run) = guest.input.recv().await.unwrap().input.unwrap()
    else {
        panic!("the guest is asked to start");
    };
    let process = run.process.unwrap();
    assert_eq!(process.root, guest::ProcessRoot::Workspace as i32);
    assert_eq!(process.argv, ["/bin/app", "--serve"]);
    assert_eq!(
        (process.cwd.as_deref(), process.user.as_deref()),
        (Some("/srv"), Some("app"))
    );
    assert_eq!(process.env.len(), 1);
    assert!(!run.stdin && run.terminal.is_none());

    // Replay and conflicts: no second workload.
    assert_eq!(
        start_workload(&f, request.clone()).await.unwrap().workload,
        started.workload
    );
    let changed = wire::StartMachineWorkloadRequest {
        cwd: "/".into(),
        ..request
    };
    assert_eq!(
        start_workload(&f, changed).await.unwrap_err().code(),
        Code::AlreadyExists
    );
    let other = workload(&id, W2, &["/bin/true"]);
    assert_eq!(
        start_workload(&f, other).await.unwrap_err().code(),
        Code::AlreadyExists
    );
    assert_eq!(f.probe.guest_processes.lock().unwrap().len(), 0);

    exits(&guest, 3).await;
    let done = until(&f, &id, |m| {
        m.workload
            .as_ref()
            .is_some_and(|w| w.state == wire::WorkloadState::Exited as i32)
    })
    .await;
    let debug = format!("{done:?}");
    let status = done.workload.unwrap();
    assert_eq!(
        status.exit.unwrap().outcome,
        Some(wire::process_exit::Outcome::Code(3))
    );
    assert!(status.failure.is_empty() && status.cleanup_failure.is_empty());
    assert_eq!(done.state, wire::MachineState::Running as i32);
    // Nothing of the output or the environment is reported.
    assert!(!debug.contains("secret"));
    assert!(!debug.contains("\"b\""));
}

#[tokio::test]
async fn a_disconnected_caller_can_replay_a_start_still_waiting_for_the_guest() {
    let f = fixture(&[], 2);
    let (machine, _) = image_machine(&f).await;
    let id = machine.machine_id;
    let request = workload(&id, W1, &["/bin/app"]);
    let service = f.service.clone();
    let first = tokio::spawn({
        let request = request.clone();
        async move { MachinesService::start_machine_workload(&service, Request::new(request)).await }
    });
    let guest = tokio::time::timeout(WAIT, async {
        loop {
            if let Some(process) = f.probe.guest_processes.lock().unwrap().pop() {
                break process;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    first.abort();

    let service = f.service.clone();
    let replay = tokio::spawn(async move {
        MachinesService::start_machine_workload(&service, Request::new(request)).await
    });
    tokio::task::yield_now().await;
    assert!(!replay.is_finished());
    assert!(f.probe.guest_processes.lock().unwrap().is_empty());
    guest
        .events
        .send(Ok(guest::ProcessEvent {
            event: Some(guest::process_event::Event::Started(guest::Started {
                id: 1,
            })),
        }))
        .await
        .unwrap();
    let result = tokio::time::timeout(WAIT, replay)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_inner();
    assert_eq!(
        result.workload.unwrap().state,
        wire::WorkloadState::Running as i32
    );
    exits(&guest, 7).await;
    let done = until(&f, &id, |m| {
        m.workload
            .as_ref()
            .is_some_and(|w| w.state == wire::WorkloadState::Exited as i32)
    })
    .await;
    assert_eq!(
        done.workload.unwrap().exit.unwrap().outcome,
        Some(wire::process_exit::Outcome::Code(7))
    );
}

#[tokio::test]
async fn a_failed_release_keeps_the_workload_exit_and_separate_cleanup_failure() {
    let f = fixture(&[], 2);
    let (machine, _) = image_machine(&f).await;
    let id = machine.machine_id;
    let request = wire::StartMachineWorkloadRequest {
        release_on_exit: true,
        ..workload(&id, W1, &["/bin/true"])
    };
    let (_, guest) = running_workload(&f, request).await;
    f.probe.stop_fails.store(true, Ordering::SeqCst);
    exits(&guest, 7).await;
    let done = until(&f, &id, |m| {
        m.state == wire::MachineState::CleanupFailed as i32
            && m.workload
                .as_ref()
                .is_some_and(|w| !w.cleanup_failure.is_empty())
    })
    .await;
    let status = done.workload.unwrap();
    assert_eq!(status.state, wire::WorkloadState::Exited as i32);
    assert_eq!(
        status.exit.unwrap().outcome,
        Some(wire::process_exit::Outcome::Code(7))
    );
    assert!(!status.cleanup_failure.contains("qemu did not exit"));
    f.probe.stop_fails.store(false, Ordering::SeqCst);
    assert_eq!(
        f.destroy(&id).await.unwrap().state,
        wire::MachineState::Destroyed as i32
    );
}

#[tokio::test]
async fn release_on_exit_destroys_the_machine_after_recording_the_exit() {
    let f = fixture(&[], 2);
    let (machine, _) = image_machine(&f).await;
    let id = machine.machine_id;
    let request = wire::StartMachineWorkloadRequest {
        release_on_exit: true,
        ..workload(&id, W1, &["/bin/true"])
    };
    let (_, guest) = running_workload(&f, request).await;
    exits(&guest, 0).await;
    let done = until(&f, &id, |m| m.state == wire::MachineState::Destroyed as i32).await;
    let status = done.workload.unwrap();
    assert_eq!(status.state, wire::WorkloadState::Exited as i32);
    assert!(status.release_on_exit && status.cleanup_failure.is_empty());
}

#[tokio::test]
async fn a_workload_is_refused_without_guessing() {
    let f = fixture(&[], 2);
    let (machine, _) = image_machine(&f).await;
    let id = machine.machine_id;
    let both = wire::StartMachineWorkloadRequest {
        image_default: true,
        ..workload(&id, W1, &["/bin/true"])
    };
    let neither = workload(&id, W1, &[]);
    for bad in [
        both,
        neither,
        workload(&id, "", &["/bin/true"]),
        workload("", W1, &["/bin/true"]),
    ] {
        assert_eq!(
            start_workload(&f, bad).await.unwrap_err().code(),
            Code::InvalidArgument
        );
    }
    assert_eq!(
        start_workload(&f, workload("missing", W1, &["/bin/true"]))
            .await
            .unwrap_err()
            .code(),
        Code::NotFound
    );
    // The test image has no command: the default is refused, and nothing stays reserved.
    let default = wire::StartMachineWorkloadRequest {
        image_default: true,
        ..workload(&id, W1, &[])
    };
    assert_eq!(
        start_workload(&f, default).await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    assert!(get(&f, &id).await.workload.is_none());
    // A machine from a system disk has no image workload.
    let disk = f.start("disk", "").await.unwrap().machine_id;
    assert_eq!(
        start_workload(&f, workload(&disk, W1, &["/bin/true"]))
            .await
            .unwrap_err()
            .code(),
        Code::FailedPrecondition
    );
    // Nothing reached a guest.
    assert!(f.probe.guest_processes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_workload_is_replaced_and_a_stopped_machine_ends_a_running_one() {
    let f = fixture(&[], 2);
    let (machine, _) = image_machine(&f).await;
    let id = machine.machine_id;
    f.probe.processes_refused.store(true, Ordering::SeqCst);
    assert_eq!(
        start_workload(&f, workload(&id, W1, &["/bin/true"]))
            .await
            .unwrap_err()
            .code(),
        Code::FailedPrecondition
    );
    let failed = get(&f, &id).await.workload.unwrap();
    assert_eq!(failed.state, wire::WorkloadState::Failed as i32);
    assert!(!failed.failure.is_empty());
    f.probe.processes_refused.store(false, Ordering::SeqCst);
    let (_, _guest) = running_workload(&f, workload(&id, W2, &["/bin/sleep"])).await;
    f.stop(&id).await.unwrap();
    let ended = get(&f, &id).await.workload.unwrap();
    assert_eq!(ended.state, wire::WorkloadState::Failed as i32);
    assert!(ended.exit.is_none());
}

fn leased(request_id: &str) -> wire::CreateMachineRequest {
    wire::CreateMachineRequest {
        request_id: request_id.into(),
        ownership_mode: wire::OwnershipMode::Lease as i32,
        ..request()
    }
}

async fn renew(f: &Fixture, id: &str) -> Result<wire::Machine, Status> {
    MachinesService::renew_machine_lease(
        &f.service,
        Request::new(wire::RenewMachineLeaseRequest {
            machine_id: id.into(),
        }),
    )
    .await
    .map(Response::into_inner)
}

#[test]
fn lease_rules_hold_on_a_synthetic_clock() {
    use crate::host_grpc::machines::workload::Lease;
    let (t0, ttl) = (Instant::now(), Duration::from_secs(10));
    let at = |secs| t0 + Duration::from_secs(secs);
    let lease = Lease::default();
    assert!(!lease.is_set());
    assert!(lease.renew(t0).is_err(), "no lease, nothing to renew");
    lease.enable(ttl);
    assert!(
        lease.renew(t0).is_err(),
        "the TTL starts when the machine runs"
    );
    assert!(!lease.due(at(1000)) && lease.remaining_ms(t0).is_none());
    lease.begin(t0);
    lease.begin(at(5)); // a second RUNNING does not restart it
    assert_eq!(lease.remaining_ms(at(4)), Some(6000));
    lease.renew(at(4)).unwrap();
    assert_eq!(lease.remaining_ms(at(4)), Some(10_000));
    assert!(!lease.due(at(13)));
    // At its deadline it has expired: expiry wins, and a renewal never revives it, whenever made.
    assert!(lease.due(at(14)));
    assert!(lease.renew(at(14)).is_err() && lease.renew(at(0)).is_err());
    assert!(
        lease.due(at(14)),
        "still to be reclaimed until a reclaim ends it"
    );
    lease.end(at(14)); // a reclaim that failed is tried again after another TTL
    assert!(!lease.due(at(23)) && lease.due(at(24)));
    // A release seen first wins over a renewal that was about to land.
    let released = Lease::default();
    released.enable(ttl);
    released.begin(t0);
    released.end(t0);
    assert!(released.renew(at(1)).is_err());
}

#[tokio::test]
async fn a_leased_machine_is_not_owned_by_a_stream_and_modes_do_not_mix() {
    let f = fixture(&[], 3);
    let machine = f.start_with(leased("l1")).await.unwrap();
    let lease = machine.machine_id.clone();
    assert_eq!(machine.ownership_mode, wire::OwnershipMode::Lease as i32);
    assert!(machine.lease_remaining_ms.is_some_and(|ms| ms > 0));
    let own = MachinesService::own_machine(&f.service, Request::new(machine_ref(&lease))).await;
    assert_eq!(own.err().unwrap().code(), Code::FailedPrecondition);
    // Another client renews it; a machine created without a mode has no lease to renew.
    assert!(
        renew(&f, &lease)
            .await
            .unwrap()
            .lease_remaining_ms
            .is_some()
    );
    let stream = f.start("s1", "").await.unwrap();
    assert_eq!(stream.ownership_mode, wire::OwnershipMode::Stream as i32);
    assert!(stream.lease_remaining_ms.is_none());
    assert_eq!(
        renew(&f, &stream.machine_id).await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    // The sweep leaves a live lease alone, and a released one cannot be renewed.
    f.service.expire();
    assert_eq!(
        get(&f, &lease).await.state,
        wire::MachineState::Running as i32
    );
    f.destroy(&lease).await.unwrap();
    assert_eq!(
        renew(&f, &lease).await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    assert_eq!(
        renew(&f, "missing").await.unwrap_err().code(),
        Code::NotFound
    );
    let unknown = wire::CreateMachineRequest {
        ownership_mode: 9,
        request_id: "bad".into(),
        ..request()
    };
    assert_eq!(
        f.start_with(unknown).await.unwrap_err().code(),
        Code::InvalidArgument
    );
}

#[tokio::test]
async fn a_detached_machine_has_no_owner_and_outlives_every_timer() {
    // A grace and a lease TTL of 50 ms would reclaim a stream or leased machine within a few sweeps.
    let f = fixture_with_lease(&[], 3, Duration::from_millis(50));
    let created = f
        .start_with(wire::CreateMachineRequest {
            request_id: "d1".into(),
            ownership_mode: wire::OwnershipMode::Detached as i32,
            ..request()
        })
        .await
        .unwrap();
    let id = created.machine_id.clone();
    assert_eq!(created.ownership_mode, wire::OwnershipMode::Detached as i32);
    assert!(created.lease_remaining_ms.is_none());
    let own = MachinesService::own_machine(&f.service, Request::new(machine_ref(&id))).await;
    assert_eq!(own.err().unwrap().code(), Code::FailedPrecondition);
    assert_eq!(
        renew(&f, &id).await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    let stream = f.start("s1", "").await.unwrap();
    for _ in 0..40 {
        f.service.expire();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        get(&f, &id).await.state,
        wire::MachineState::Running as i32,
        "the sweep left the detached machine alone"
    );
    // A stream machine created beside it was reclaimed, which shows the sweep ran.
    assert_eq!(
        get(&f, &stream.machine_id).await.state,
        wire::MachineState::Destroyed as i32
    );
    // Stopped, it is still kept and still reports its mode.
    let stopped = f.stop(&id).await.unwrap();
    assert_eq!(stopped.ownership_mode, wire::OwnershipMode::Detached as i32);
    for _ in 0..40 {
        f.service.expire();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(get(&f, &id).await.state, wire::MachineState::Stopped as i32);
    f.destroy(&id).await.unwrap();
    assert_eq!(
        get(&f, &id).await.state,
        wire::MachineState::Destroyed as i32
    );
}

#[tokio::test]
async fn the_sweep_reclaims_an_expired_lease_and_renewal_cannot_bring_it_back() {
    let f = fixture_with_lease(&[], 2, Duration::from_millis(50));
    let id = f.start_with(leased("l1")).await.unwrap().machine_id;
    // The host's own sweep ends it once the TTL has run out; no timing is asserted.
    until_sweep(&f, &id).await;
    assert_eq!(
        renew(&f, &id).await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    assert_eq!(
        get(&f, &id).await.state,
        wire::MachineState::Destroyed as i32
    );
}

async fn until_sweep(f: &Fixture, id: &str) {
    for _ in 0..2000 {
        f.service.expire();
        if get(f, id).await.state == wire::MachineState::Destroyed as i32 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the sweep never reclaimed the machine");
}

#[tokio::test]
async fn a_fork_lives_as_its_own_request_asks_and_not_as_its_source() {
    let f = fixture_with_lease(&[], 3, Duration::from_millis(50));
    let source = f
        .start_with(wire::CreateMachineRequest {
            request_id: "d1".into(),
            ownership_mode: wire::OwnershipMode::Detached as i32,
            ..request()
        })
        .await
        .unwrap()
        .machine_id;
    let fork = |id: &str, mode: i32| {
        f.fork_with(wire::ForkMachineRequest {
            request_id: id.into(),
            source: source.clone(),
            ownership_mode: mode,
            ..Default::default()
        })
    };
    assert_eq!(
        fork("f0", 99).await.unwrap_err().code(),
        Code::InvalidArgument
    );
    let kept = fork("f1", wire::OwnershipMode::Detached as i32)
        .await
        .unwrap();
    assert_eq!(kept.ownership_mode, wire::OwnershipMode::Detached as i32);
    // The other two modes end with their time, which shows the sweep ran.
    for (id, mode) in [
        ("f2", wire::OwnershipMode::Unspecified),
        ("f3", wire::OwnershipMode::Lease),
    ] {
        until_sweep(&f, &fork(id, mode as i32).await.unwrap().machine_id).await;
    }
    assert_eq!(
        get(&f, &kept.machine_id).await.state,
        wire::MachineState::Running as i32
    );
}

/// Replaces the configuration the catalog keeps for the image with digest `digest`; the
/// archive helper's image declares no command.
fn set_image_config(f: &Fixture, digest: &str, config: serde_json::Value) {
    fn find(dir: &Path, name: &str) -> Option<PathBuf> {
        for entry in fs::read_dir(dir).ok()? {
            let path = entry.ok()?.path();
            if path.file_name().is_some_and(|file| file == name) {
                return Some(path);
            }
            if path.is_dir()
                && !path.is_symlink()
                && let Some(found) = find(&path, name)
            {
                return Some(found);
            }
        }
        None
    }
    let hex = digest.strip_prefix("sha256:").unwrap();
    let meta = find(&f.store, &format!("{hex}.json")).expect("the image's metadata");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
    value["config_json"] = config.to_string().into();
    fs::write(&meta, serde_json::to_vec(&value).unwrap()).unwrap();
}

#[tokio::test]
async fn the_image_default_is_its_entrypoint_then_its_cmd_and_leaves_the_directory_to_the_image() {
    let f = fixture(&[], 2);
    let (machine, digest) = image_machine(&f).await;
    let id = machine.machine_id;
    set_image_config(
        &f,
        &digest,
        serde_json::json!({"config": {"Entrypoint": ["/bin/app", "--x"], "Cmd": ["serve"], "WorkingDir": "/srv"}}),
    );
    let default = wire::StartMachineWorkloadRequest {
        image_default: true,
        env: vec![wire::ProcessEnv {
            key: "A".into(),
            value: "b".into(),
        }],
        ..workload(&id, W1, &[])
    };
    let (_, mut guest) = running_workload(&f, default).await;
    let guest::run_input::Input::Start(run) = guest.input.recv().await.unwrap().input.unwrap()
    else {
        panic!("the guest is asked to start");
    };
    let process = run.process.unwrap();
    assert_eq!(process.argv, ["/bin/app", "--x", "serve"]);
    // The image's WorkingDir and user are applied by the guest in the image's root; the host
    // sends only what the caller overrode.
    assert_eq!((process.cwd, process.user), (None, None));
    assert_eq!(process.root, guest::ProcessRoot::Workspace as i32);
    assert_eq!(process.env.len(), 1);
    exits(&guest, 0).await;
    until(&f, &id, |m| {
        m.workload
            .as_ref()
            .is_some_and(|w| w.state == wire::WorkloadState::Exited as i32)
    })
    .await;

    // An override of the directory is passed through on a second machine.
    let second = f
        .start_with(wire::CreateMachineRequest {
            request_id: "img2".into(),
            disk_id: String::new(),
            image: Some(wire::ImageRef {
                host_id: String::new(),
                reference: digest.clone(),
            }),
            ..request()
        })
        .await
        .unwrap()
        .machine_id;
    let default = wire::StartMachineWorkloadRequest {
        image_default: true,
        cwd: "/work".into(),
        ..workload(&second, W2, &[])
    };
    let (_, mut guest) = running_workload(&f, default).await;
    let guest::run_input::Input::Start(run) = guest.input.recv().await.unwrap().input.unwrap()
    else {
        panic!("the guest is asked to start");
    };
    assert_eq!(run.process.unwrap().cwd.as_deref(), Some("/work"));
}

#[tokio::test]
async fn an_image_without_a_valid_default_command_is_refused_and_leaves_nothing_reserved() {
    let f = fixture(&[], 2);
    let (machine, digest) = image_machine(&f).await;
    let id = machine.machine_id;
    for config in [
        serde_json::json!({"config": {}}),
        serde_json::json!({"config": {"Entrypoint": [], "Cmd": []}}),
        serde_json::json!({"config": {"Entrypoint": "/bin/app"}}),
        serde_json::json!({"config": {"Cmd": ["ok", 7]}}),
        serde_json::json!({"config": {"Entrypoint": [""]}}),
    ] {
        set_image_config(&f, &digest, config);
        let default = wire::StartMachineWorkloadRequest {
            image_default: true,
            ..workload(&id, W1, &[])
        };
        let error = start_workload(&f, default).await.unwrap_err();
        assert_eq!(error.code(), Code::FailedPrecondition);
        assert!(get(&f, &id).await.workload.is_none());
    }
    assert!(f.probe.guest_processes.lock().unwrap().is_empty());
}

/// The result of a process start by `start`, whose guest answers it at once.
async fn run_process(f: &Fixture, start: wire::ProcessStart) -> Result<(), Status> {
    let (feed, receiver) = tokio::sync::mpsc::channel(1);
    feed.send(Ok(wire::RunMachineProcessRequest {
        message: Some(wire::run_machine_process_request::Message::Start(start)),
    }))
    .await
    .unwrap();
    let call = tokio::spawn(process::run(
        f.service.inner().unwrap(),
        me(),
        tokio_stream::wrappers::ReceiverStream::new(receiver),
    ));
    let guest = loop {
        if call.is_finished() {
            return call.await.unwrap().map(|_| ());
        }
        if let Some(process) = f.probe.guest_processes.lock().unwrap().pop() {
            break process;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    guest
        .events
        .send(Ok(guest::ProcessEvent {
            event: Some(guest::process_event::Event::Started(guest::Started {
                id: 1,
            })),
        }))
        .await
        .unwrap();
    call.await.unwrap().map(|_| ())?;
    f.probe.guest_processes.lock().unwrap().push(guest);
    Ok(())
}

#[tokio::test]
async fn a_process_started_with_the_image_default_runs_it_and_refuses_what_cannot() {
    let f = fixture(&[], 2);
    let (machine, digest) = image_machine(&f).await;
    let id = machine.machine_id;
    let default = wire::ProcessStart {
        machine_id: id.clone(),
        image_default: true,
        ..Default::default()
    };
    // Both an argv and the image default, and neither, are refused before the machine is looked at.
    for start in [
        wire::ProcessStart {
            argv: vec!["/bin/x".into()],
            ..default.clone()
        },
        wire::ProcessStart {
            image_default: false,
            ..default.clone()
        },
    ] {
        assert_eq!(
            run_process(&f, start).await.unwrap_err().code(),
            Code::InvalidArgument
        );
    }
    set_image_config(&f, &digest, serde_json::json!({"config": {}}));
    assert_eq!(
        run_process(&f, default.clone()).await.unwrap_err().code(),
        Code::FailedPrecondition
    );
    set_image_config(
        &f,
        &digest,
        serde_json::json!({"config": {"Entrypoint": ["/bin/app", "--x"], "Cmd": ["serve"]}}),
    );
    run_process(&f, default).await.unwrap();
    let mut guest = f.probe.guest_processes.lock().unwrap().pop().unwrap();
    let guest::run_input::Input::Start(run) = guest.input.recv().await.unwrap().input.unwrap()
    else {
        panic!("the guest is asked to start");
    };
    assert_eq!(run.process.unwrap().argv, ["/bin/app", "--x", "serve"]);

    // A system disk has no image.
    let disk = f.start("sys", "").await.unwrap().machine_id;
    let error = run_process(
        &f,
        wire::ProcessStart {
            machine_id: disk,
            image_default: true,
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
}

#[tokio::test]
async fn request_id_must_be_a_uuid_version_4() {
    let f = fixture(&[], 2);
    let (machine, _) = image_machine(&f).await;
    for bad in [
        "w1",
        "",
        "00000000-0000-1000-8000-000000000001",
        "00000000-0000-4000-c000-000000000001",
        "00000000-0000-4000-8000-00000000000g",
        "00000000000040008000000000000001",
        "00000000-0000-4000-8000-0000000000011",
    ] {
        let error = start_workload(&f, workload(&machine.machine_id, bad, &["/bin/true"]))
            .await
            .unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{bad}");
    }
    // Case does not matter, and nothing was reserved by the refusals.
    assert!(get(&f, &machine.machine_id).await.workload.is_none());
    let upper = "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE";
    let (started, _guest) =
        running_workload(&f, workload(&machine.machine_id, upper, &["/bin/true"])).await;
    assert!(started.workload.is_some());
}

#[tokio::test]
async fn list_machines_walks_pages_in_id_order_and_rejects_foreign_tokens() {
    let f = fixture(&[], 4);
    let mut ids = Vec::new();
    for n in 0..3 {
        ids.push(f.start(&format!("r{n}"), "").await.unwrap().machine_id);
    }
    ids.sort();
    let page = |size: i32, token: &str| {
        MachinesService::list_machines(
            &f.service,
            Request::new(wire::ListMachinesRequest {
                page_size: size,
                page_token: token.into(),
            }),
        )
    };
    let mut seen = Vec::new();
    let mut token = String::new();
    loop {
        let reply = page(1, &token).await.unwrap().into_inner();
        assert!(reply.machines.len() <= 1);
        seen.extend(reply.machines.into_iter().map(|m| m.machine_id));
        if reply.next_page_token.is_empty() {
            break;
        }
        token = reply.next_page_token;
    }
    assert_eq!(seen, ids);
    assert_eq!(
        page(0, "v1.images.00").await.err().unwrap().code(),
        Code::InvalidArgument
    );
    assert_eq!(
        page(-1, "").await.err().unwrap().code(),
        Code::InvalidArgument
    );
}

#[tokio::test]
async fn a_machine_has_exactly_one_source_checked_before_anything_is_created() {
    let f = fixture(&[], 2);
    let with = |image: Option<&str>, disk: &str| wire::CreateMachineRequest {
        request_id: "c1".into(),
        disk_id: disk.into(),
        image: image.map(|reference| wire::ImageRef {
            host_id: String::new(),
            reference: reference.into(),
        }),
        ..request()
    };
    // Both sources, or none, are refused before anything is created or pulled.
    for (conflicting, fields) in [
        (with(Some("app"), "base"), Some("disk_id,image")),
        (with(None, ""), None),
    ] {
        let error = f.start_with(conflicting).await.unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument, "{error}");
        let (_, metadata) = reason::details(&error).unwrap();
        assert_eq!(metadata.get("fields").map(String::as_str), fields);
    }
    assert_eq!(f.probe.boots.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_workload_is_isolated_only_when_the_host_enables_it() {
    for enabled in [false, true] {
        let f = fixture(&[], 2);
        let f = if enabled { with_statistics(f) } else { f };
        let id = image_machine(&f).await.0.machine_id;
        let (_, mut guest) = running_workload(&f, workload(&id, W1, &["/app"])).await;
        let guest::run_input::Input::Start(run) = tokio::time::timeout(WAIT, guest.input.recv())
            .await
            .unwrap()
            .unwrap()
            .input
            .unwrap()
        else {
            panic!("the guest is first asked to start");
        };
        assert_eq!(run.guest_statistics, enabled);
    }
}
