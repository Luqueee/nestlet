use super::*;
use nestlet_protocol::v3 as guest;
use tokio::sync::mpsc;
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
use wire::run_machine_process_request::Message as Up;
use wire::run_machine_process_response::Message as Down;

type Feed = mpsc::Sender<Result<wire::RunMachineProcessRequest, Status>>;
type Out = ReceiverStream<Result<wire::RunMachineProcessResponse, Status>>;

const WAIT: Duration = Duration::from_secs(5);

fn start(id: &str) -> wire::ProcessStart {
    wire::ProcessStart {
        machine_id: id.into(),
        argv: vec!["/bin/sh".into()],
        stdin: true,
        ..Default::default()
    }
}

fn up(message: Up) -> Result<wire::RunMachineProcessRequest, Status> {
    Ok(wire::RunMachineProcessRequest {
        message: Some(message),
    })
}

/// Opens a process whose guest announces it as soon as it has it, with id 1.
async fn open(f: &Fixture, start: wire::ProcessStart) -> Result<(Feed, Out), Status> {
    open_with(f, start, true).await
}

/// Opens a process whose guest never announces it.
async fn open_unannounced(f: &Fixture, start: wire::ProcessStart) -> Result<(Feed, Out), Status> {
    open_with(f, start, false).await
}

async fn open_with(
    f: &Fixture,
    start: wire::ProcessStart,
    announce: bool,
) -> Result<(Feed, Out), Status> {
    let (feed, receiver) = mpsc::channel(8);
    feed.send(up(Up::Start(start))).await.unwrap();
    let run = process::run(
        f.service.inner().unwrap(),
        me(),
        ReceiverStream::new(receiver),
    );
    tokio::pin!(run);
    let mut announced = false;
    loop {
        tokio::select! {
            out = &mut run => return out.map(|out| (feed, out)),
            () = tokio::time::sleep(Duration::from_millis(5)) => {
                let waiting = f.probe.guest_processes.lock().unwrap();
                if let Some(process) = waiting.first().filter(|_| announce && !announced) {
                    process.events.try_send(Ok(guest::ProcessEvent {
                        event: Some(guest::process_event::Event::Started(guest::Started { id: 1 })),
                    })).unwrap();
                    announced = true;
                }
            }
        }
    }
}

fn taken(f: &Fixture) -> GuestProcess {
    f.probe.guest_processes.lock().unwrap().remove(0)
}

async fn next(out: &mut Out) -> Option<Result<wire::RunMachineProcessResponse, Status>> {
    tokio::time::timeout(WAIT, out.next())
        .await
        .expect("the host answers")
}

async fn down(out: &mut Out) -> Down {
    next(out).await.unwrap().unwrap().message.unwrap()
}

async fn from_host(process: &mut GuestProcess) -> guest::run_input::Input {
    tokio::time::timeout(WAIT, process.input.recv())
        .await
        .expect("the host sends")
        .expect("the host's input is open")
        .input
        .unwrap()
}

async fn says(process: &GuestProcess, event: guest::process_event::Event) {
    process
        .events
        .send(Ok(guest::ProcessEvent { event: Some(event) }))
        .await
        .unwrap();
}

async fn guest_stream_ended(process: &GuestProcess) {
    tokio::time::timeout(WAIT, process.events.closed())
        .await
        .expect("the host ended the guest's stream");
}

/// An SDK keeps one connection to the host for all it does.
#[cfg(unix)]
#[tokio::test]
async fn unread_input_does_not_stop_other_calls_on_the_same_connection() {
    use tonic::{client::Grpc, codec::ProstCodec, codegen::http::uri::PathAndQuery};
    use wire::machines_service_server::MachinesServiceServer;
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let (client_io, host_io) = tokio::net::UnixStream::pair().unwrap();
    let service = f.service.clone();
    tokio::spawn(async move {
        let incoming =
            tokio_stream::once(Ok::<_, std::io::Error>(host_io)).chain(tokio_stream::pending());
        super::super::super::serve::server()
            .add_service(MachinesServiceServer::new(service))
            .serve_with_incoming(incoming)
            .await
            .unwrap();
    });
    let mut client_io = Some(client_io);
    let channel = tonic::transport::Endpoint::from_static("http://[::]:50051")
        .connect_with_connector(tower::service_fn(move |_| {
            let stream = client_io.take().expect("one connection");
            async move { Ok::<_, std::io::Error>(hyper_util::rt::TokioIo::new(stream)) }
        }))
        .await
        .unwrap();
    // The host's build generates no client.
    let mut client = Grpc::new(channel.clone());
    // Processes that never read their input, each with a client that keeps writing it.
    let (written, mut writes) = tokio::sync::watch::channel(0);
    let mut unread = Vec::new();
    for number in 1..=3 {
        let (feed, receiver) = mpsc::channel(1);
        feed.send(wire::RunMachineProcessRequest {
            message: Some(Up::Start(start(&id))),
        })
        .await
        .unwrap();
        let mut runner = Grpc::new(channel.clone());
        runner.ready().await.unwrap();
        let opened = tokio::spawn(async move {
            runner
                .streaming::<_, _, wire::RunMachineProcessResponse, _>(
                    Request::new(ReceiverStream::new(receiver)),
                    PathAndQuery::from_static(
                        "/nestlet.machines.v1.MachinesService/RunMachineProcess",
                    ),
                    ProstCodec::default(),
                )
                .await
        });
        tokio::time::timeout(WAIT, async {
            while f.probe.guest_processes.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a process never started");
        let process = taken(&f);
        says(
            &process,
            guest::process_event::Event::Started(guest::Started { id: number }),
        )
        .await;
        let output = opened.await.unwrap().unwrap();
        let written = written.clone();
        tokio::spawn(async move {
            let chunk = wire::RunMachineProcessRequest {
                message: Some(Up::Stdin(vec![0; 64 * 1024])),
            };
            while feed.send(chunk.clone()).await.is_ok() {
                written.send_modify(|bytes| *bytes += 64 * 1024);
            }
        });
        unread.push((process, output));
        // Until the writer is blocked: nothing more was taken for a while.
        while tokio::time::timeout(Duration::from_millis(250), writes.changed())
            .await
            .is_ok()
        {}
    }
    assert!(*writes.borrow() < 3 * 4 * 1024 * 1024, "backpressure");

    client.ready().await.unwrap();
    let get = client.unary::<_, wire::Machine, _>(
        Request::new(machine_ref::<wire::GetMachineRequest>(&id)),
        PathAndQuery::from_static("/nestlet.machines.v1.MachinesService/GetMachine"),
        ProstCodec::default(),
    );
    tokio::time::timeout(WAIT, get)
        .await
        .expect("another call on the connection was never answered")
        .unwrap();
}

/// A running machine with one process the guest has started.
async fn running() -> (Fixture, String, Feed, Out, GuestProcess) {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let (feed, mut out) = open(&f, start(&id)).await.unwrap();
    let guest = taken(&f);
    assert!(matches!(down(&mut out).await, Down::Started(true)));
    (f, id, feed, out, guest)
}

#[tokio::test]
async fn a_process_relays_input_and_output_and_ends_with_its_exit() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let (feed, mut out) = open(
        &f,
        wire::ProcessStart {
            env: vec![wire::ProcessEnv {
                key: "A".into(),
                value: "b".into(),
            }],
            user: "app:web".into(),
            ..start(&id)
        },
    )
    .await
    .unwrap();
    let mut guest = taken(&f);
    // A system disk has no image defaults: `/` and a PATH, with the user resolved by the guest.
    let guest::run_input::Input::Start(run) = from_host(&mut guest).await else {
        panic!("the guest is first asked to start");
    };
    let process = run.process.unwrap();
    assert_eq!(process.root, guest::ProcessRoot::Guest as i32);
    assert_eq!(process.argv, ["/bin/sh"]);
    assert_eq!(process.cwd.as_deref(), Some("/"));
    assert_eq!(process.user.as_deref(), Some("app:web"));
    let env: Vec<_> = process.env.iter().map(|e| (&*e.key, &*e.value)).collect();
    assert_eq!(env, [("A", "b"), ("PATH", GUEST_PATH)]);
    assert!(run.stdin && run.terminal.is_none());

    says(&guest, guest::process_event::Event::Stdout(b"out".to_vec())).await;
    says(&guest, guest::process_event::Event::Stderr(b"err".to_vec())).await;
    assert!(matches!(down(&mut out).await, Down::Started(true)));
    assert!(matches!(down(&mut out).await, Down::Stdout(data) if data == b"out"));
    assert!(matches!(down(&mut out).await, Down::Stderr(data) if data == b"err"));

    // Input reaches the guest in frames the agent accepts.
    feed.send(up(Up::Stdin(vec![7; 20000]))).await.unwrap();
    let mut sizes = Vec::new();
    while sizes.iter().sum::<usize>() < 20000 {
        let guest::run_input::Input::Stdin(frame) = from_host(&mut guest).await else {
            panic!("only stdin so far");
        };
        sizes.push(frame.len());
    }
    assert_eq!(sizes, [8192, 8192, 3616]);
    feed.send(up(Up::Eof(true))).await.unwrap();
    assert!(matches!(
        from_host(&mut guest).await,
        guest::run_input::Input::Eof(true)
    ));

    says(
        &guest,
        guest::process_event::Event::Exited(guest::Exited {
            outcome: Some(guest::exited::Outcome::Code(3)),
        }),
    )
    .await;
    let Down::Exit(exit) = down(&mut out).await else {
        panic!("the exit is last");
    };
    assert_eq!(exit.outcome, Some(wire::process_exit::Outcome::Code(3)));
    assert!(next(&mut out).await.is_none());
    // The guest stream is gone, so the machine can power off.
    guest_stream_ended(&guest).await;
}

#[tokio::test]
async fn a_closed_request_stream_is_the_end_of_input() {
    let (_f, _id, feed, _out, mut guest) = running().await;
    let _start = from_host(&mut guest).await;
    drop(feed);
    assert!(matches!(
        from_host(&mut guest).await,
        guest::run_input::Input::Eof(true)
    ));
}

#[tokio::test]
async fn a_terminal_process_takes_resizes_and_one_without_refuses_them() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let size = |rows| wire::TerminalSize { rows, cols: 80 };
    let (feed, mut out) = open(
        &f,
        wire::ProcessStart {
            terminal: Some(size(24)),
            stdin: false,
            ..start(&id)
        },
    )
    .await
    .unwrap();
    let mut guest = taken(&f);
    let guest::run_input::Input::Start(run) = from_host(&mut guest).await else {
        panic!("start first");
    };
    assert_eq!(
        run.terminal,
        Some(guest::TerminalSize { rows: 24, cols: 80 })
    );
    feed.send(up(Up::Resize(size(30)))).await.unwrap();
    assert!(matches!(
        from_host(&mut guest).await,
        guest::run_input::Input::Resize(guest::TerminalSize { rows: 30, cols: 80 })
    ));
    assert!(matches!(down(&mut out).await, Down::Started(true)));
    feed.send(up(Up::Resize(size(0)))).await.unwrap();
    let error = next(&mut out).await.unwrap().unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    guest_stream_ended(&guest).await;
    // Input that was not asked for.
    let (feed, mut out) = open(
        &f,
        wire::ProcessStart {
            stdin: false,
            ..start(&id)
        },
    )
    .await
    .unwrap();
    let guest = taken(&f);
    assert!(matches!(down(&mut out).await, Down::Started(true)));
    feed.send(up(Up::Stdin(vec![1]))).await.unwrap();
    assert_eq!(
        next(&mut out).await.unwrap().unwrap_err().code(),
        Code::InvalidArgument
    );
    guest_stream_ended(&guest).await;
}

#[tokio::test]
async fn input_that_breaks_the_protocol_ends_the_process_with_invalid_argument() {
    for bad in [
        Up::Stdin(vec![0; 1024 * 1024 + 1]),
        Up::Resize(wire::TerminalSize { rows: 1, cols: 1 }),
        Up::Start(start("x")),
    ] {
        let (_f, _id, feed, mut out, guest) = running().await;
        feed.send(up(bad)).await.unwrap();
        let error = next(&mut out).await.unwrap().unwrap_err();
        assert_eq!(error.code(), Code::InvalidArgument);
        guest_stream_ended(&guest).await;
    }
    // Input twice ended.
    let (_f, _id, feed, mut out, guest) = running().await;
    feed.send(up(Up::Eof(true))).await.unwrap();
    feed.send(up(Up::Eof(true))).await.unwrap();
    assert_eq!(
        next(&mut out).await.unwrap().unwrap_err().code(),
        Code::InvalidArgument
    );
    guest_stream_ended(&guest).await;
}

#[tokio::test]
async fn a_malformed_start_is_invalid_and_opens_nothing() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let env = |key: &str| wire::ProcessEnv {
        key: key.into(),
        value: "v".into(),
    };
    let bad: Vec<wire::ProcessStart> = vec![
        wire::ProcessStart {
            machine_id: String::new(),
            ..start(&id)
        },
        wire::ProcessStart {
            argv: vec![],
            ..start(&id)
        },
        wire::ProcessStart {
            argv: vec![String::new()],
            ..start(&id)
        },
        wire::ProcessStart {
            argv: vec!["a\0b".into()],
            ..start(&id)
        },
        wire::ProcessStart {
            cwd: "relative".into(),
            ..start(&id)
        },
        wire::ProcessStart {
            cwd: "/a\0".into(),
            ..start(&id)
        },
        wire::ProcessStart {
            env: vec![env("A"), env("A")],
            ..start(&id)
        },
        wire::ProcessStart {
            env: vec![env("A=B")],
            ..start(&id)
        },
        wire::ProcessStart {
            env: vec![env("")],
            ..start(&id)
        },
        wire::ProcessStart {
            user: "u".repeat(257),
            ..start(&id)
        },
        wire::ProcessStart {
            user: "a\0".into(),
            ..start(&id)
        },
        wire::ProcessStart {
            argv: vec!["x".repeat(16385)],
            ..start(&id)
        },
        wire::ProcessStart {
            terminal: Some(wire::TerminalSize { rows: 0, cols: 1 }),
            ..start(&id)
        },
        wire::ProcessStart {
            argv: vec!["x".repeat(16384); 5],
            ..start(&id)
        },
    ];
    for start in bad {
        let error = open(&f, start.clone()).await.expect_err("refused");
        assert_eq!(error.code(), Code::InvalidArgument, "{start:?}");
    }
    // The first message must be the start.
    let (feed, receiver) = mpsc::channel(1);
    feed.send(up(Up::Eof(true))).await.unwrap();
    let error = process::run(
        f.service.inner().unwrap(),
        me(),
        ReceiverStream::new(receiver),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error.code(), Code::InvalidArgument);
    assert!(f.probe.guest_processes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_a_running_known_machine_with_a_capable_guest_starts_a_process() {
    let f = fixture(&[], 1);
    assert_eq!(
        open(&f, start("nope")).await.err().unwrap().code(),
        Code::NotFound
    );
    let id = f.start("r1", "").await.unwrap().machine_id;
    f.probe.processes_refused.store(true, Ordering::SeqCst);
    let refused = open(&f, start(&id)).await.err().unwrap();
    assert_eq!(refused.code(), Code::FailedPrecondition);
    assert_reason(
        &refused,
        "unsupported_capability",
        &[("capability", "foreground")],
    );
    f.stop(&id).await.unwrap();
    assert_eq!(
        open(&f, start(&id)).await.err().unwrap().code(),
        Code::FailedPrecondition
    );
}

#[tokio::test]
async fn shutdown_cancels_a_full_process_relay_without_signalling_an_unrelated_child() {
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let (sleep, args) = if cfg!(windows) {
        ("ping", &["-n", "30", "127.0.0.1"][..])
    } else {
        ("sleep", &["30"][..])
    };
    let mut unrelated = ChildGuard(
        std::process::Command::new(sleep)
            .args(args)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let (f, _id, feed, mut out, guest) = running().await;
    for _ in 0..4 {
        says(&guest, guest::process_event::Event::Stdout(vec![1])).await;
    }
    tokio::time::timeout(WAIT, async {
        while out.as_ref().len() < 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("process output did not fill");
    let service = f.service.clone();
    tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false))),
    )
    .await
    .expect("shutdown waited on a full process output")
    .unwrap()
    .unwrap();

    assert!(unrelated.0.try_wait().unwrap().is_none());
    assert_eq!(*f.probe.process_stops.lock().unwrap(), [1]);
    tokio::time::timeout(WAIT, feed.closed())
        .await
        .expect("process input task remained open");
    guest_stream_ended(&guest).await;
    tokio::time::timeout(WAIT, async { while out.next().await.is_some() {} })
        .await
        .expect("process output remained open");
}

#[tokio::test]
async fn shutdown_reports_an_unconfirmed_process_relay_and_can_retry() {
    let (f, _id, _feed, _out, guest) = running().await;
    f.probe.stop_hold.store(true, Ordering::SeqCst);
    let service = f.service.clone();
    let result = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false))),
    )
    .await
    .expect("shutdown did not bound its wait")
    .unwrap();
    assert!(result.unwrap_err().contains("stream producer cleanup"));
    f.probe.stop_hold.store(false, Ordering::SeqCst);
    guest_stream_ended(&guest).await;
    let service = f.service.clone();
    tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false))),
    )
    .await
    .expect("shutdown retry did not complete")
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn shutdown_cancels_a_process_request_waiting_for_its_header() {
    let f = fixture(&[], 1);
    let (_feed, receiver) = mpsc::channel(1);
    let service = f.service.clone();
    let task = tokio::spawn(async move {
        service
            .run_machine_process_stream(me(), ReceiverStream::new(receiver))
            .await
    });
    let inner = f.service.inner().unwrap();
    tokio::time::timeout(WAIT, async {
        while inner.gate.lock().unwrap().streams == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("process request was not admitted");
    let service = f.service.clone();
    tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || service.shutdown(&AtomicBool::new(false))),
    )
    .await
    .expect("shutdown waited for a process header")
    .unwrap()
    .unwrap();
    let error = task
        .await
        .unwrap()
        .expect_err("process request survived shutdown");
    assert_eq!(error.code(), Code::Unavailable);
}

#[tokio::test]
async fn cancelling_ends_the_guest_process_and_frees_the_machine() {
    let (f, id, feed, out, guest) = running().await;
    drop(out);
    guest_stream_ended(&guest).await;
    drop(feed);
    // Nothing is left to wait for.
    let slot = f.service.inner().unwrap().slot(&id, me()).unwrap();
    slot.procs.close_and_join(WAIT).unwrap();
}

#[tokio::test]
async fn stopping_sealing_and_destroying_end_processes_before_the_guest_goes() {
    for how in ["stop", "seal", "destroy"] {
        let (f, id, _feed, mut out, guest) = running().await;
        match how {
            "stop" => f.stop(&id).await.map(drop),
            "seal" => f.seal(&id, "next").await.map(drop),
            _ => f.destroy(&id).await.map(drop),
        }
        .unwrap();
        let error = next(&mut out).await.unwrap().unwrap_err();
        assert_eq!(error.code(), Code::Aborted, "{how}");
        assert_eq!(f.probe.open_at_shutdown.load(Ordering::SeqCst), 0, "{how}");
        guest_stream_ended(&guest).await;
    }
}

#[tokio::test]
async fn a_failed_seal_that_leaves_the_guest_running_keeps_it_usable() {
    let (f, id, _feed, mut out, _guest) = running().await;
    f.probe.seal_fails.store(true, Ordering::SeqCst);
    assert!(f.seal(&id, "next").await.is_err());
    // The process was ended for the seal; the machine, still running, takes new ones.
    assert_eq!(
        next(&mut out).await.unwrap().unwrap_err().code(),
        Code::Aborted
    );
    open(&f, start(&id)).await.unwrap();
}

#[tokio::test]
async fn a_restarted_machine_takes_processes_again() {
    let (f, id, _feed, _out, _guest) = running().await;
    f.stop(&id).await.unwrap();
    assert_eq!(
        open(&f, start(&id)).await.err().unwrap().code(),
        Code::FailedPrecondition
    );
    MachinesService::restart_machine(
        &f.service,
        Request::new(wire::RestartMachineRequest {
            request_id: "restart".into(),
            machine_id: id.clone(),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    open(&f, start(&id)).await.unwrap();
}

#[tokio::test]
async fn a_process_that_will_not_end_leaves_the_machine_cleanup_failed_until_it_does() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let slot = f.service.inner().unwrap().slot(&id, me()).unwrap();
    // A registration the machine cannot cancel: nothing relays it.
    let stuck = slot.procs.register().unwrap();
    let error = f.stop(&id).await.unwrap_err();
    assert_eq!(error.code(), Code::Internal);
    assert_eq!(slot.machine().state, MachineState::CleanupFailed as i32);
    assert_eq!(slot.machine().cleanup_failure, "machine cleanup failed");
    // The guest was not powered off over it, and a destroy that cannot finish says so too.
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 1);
    assert_eq!(
        f.destroy(&id).await.unwrap().state,
        MachineState::CleanupFailed as i32
    );
    drop(stuck);
    assert_eq!(
        f.destroy(&id).await.unwrap().state,
        MachineState::Destroyed as i32
    );
    assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_guest_that_exited_is_a_stopped_machine_and_any_other_loss_is_unavailable() {
    let (f, id, _feed, mut out, guest) = running().await;
    f.probe.exited.store(true, Ordering::SeqCst);
    drop(guest);
    let error = next(&mut out).await.unwrap().unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    let inspected = MachinesService::get_machine(&f.service, Request::new(machine_ref(&id)))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(inspected.state, MachineState::Stopped as i32);

    let (f, id, _feed, mut out, guest) = running().await;
    drop(guest);
    let error = next(&mut out).await.unwrap().unwrap_err();
    assert_eq!(error.code(), Code::Unavailable);
    let inspected = MachinesService::get_machine(&f.service, Request::new(machine_ref(&id)))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(inspected.state, MachineState::Running as i32);
}

#[tokio::test]
async fn the_guests_own_text_is_not_passed_on() {
    let (_f, _id, _feed, mut out, guest) = running().await;
    says(
        &guest,
        guest::process_event::Event::OutputFailure("password=hunter2".into()),
    )
    .await;
    let error = next(&mut out).await.unwrap().unwrap_err();
    assert_eq!(error.code(), Code::Unavailable);
    assert!(!format!("{error:?}").contains("hunter2"));
}

#[tokio::test]
async fn output_that_does_not_end_is_explained() {
    let (_f, _id, _feed, mut out, guest) = running().await;
    says(
        &guest,
        guest::process_event::Event::OutputFailure(
            "output incomplete: inherited pipe remained open".into(),
        ),
    )
    .await;
    let error = next(&mut out).await.unwrap().unwrap_err();
    assert_eq!(error.code(), Code::Unavailable);
    assert!(
        error
            .message()
            .contains("its output did not end within a second and may be incomplete"),
        "{error}"
    );
}

#[tokio::test]
async fn the_guests_refusals_keep_their_code_but_not_their_text() {
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    for (given, expected) in [
        (Code::InvalidArgument, Code::InvalidArgument),
        (Code::ResourceExhausted, Code::ResourceExhausted),
        (Code::Internal, Code::Unavailable),
    ] {
        let mapped = process::guest_status(&Status::new(given, "unknown user secret"));
        assert_eq!(mapped.code(), expected);
        assert!(!mapped.message().contains("secret"));
    }
    let _ = id;
}

#[tokio::test]
async fn processes_close_open_and_count() {
    let procs = Arc::new(Procs::default());
    let mut live = procs.register().unwrap();
    let error = procs.close_and_join(Duration::from_millis(10)).unwrap_err();
    assert_eq!(error, process::JoinError::Stuck(1));
    assert_eq!(code_of(procs.register()), Code::Aborted);
    live.confirm();
    drop(live);
    procs.close_and_join(Duration::from_millis(10)).unwrap();
    procs.reopen();
    drop(procs.register().unwrap());
}

#[test]
fn processes_attached_to_one_machine_are_limited() {
    let procs = Arc::new(Procs::default());
    let mut held: Vec<_> = (0..process::MAX_ATTACHED)
        .map(|_| procs.register().unwrap())
        .collect();
    assert_eq!(code_of(procs.register()), Code::ResourceExhausted);
    held.pop();
    held.push(procs.register().unwrap());
}

fn state_of(f: &Fixture, id: &str) -> i32 {
    f.service
        .inner()
        .unwrap()
        .slot(id, me())
        .unwrap()
        .machine()
        .state
}

#[test]
fn only_a_confirmation_or_a_forgotten_announced_process_counts_as_ended() {
    let answer = |confirmed| Ok(guest::StopResponse { confirmed });
    assert!(process::stop_confirmed(answer(true)));
    assert!(!process::stop_confirmed(answer(false)));
    // The agent forgets a process only after reaping it.
    assert!(process::stop_confirmed(Err(Status::not_found(
        "execution not found"
    ))));
    for code in [
        Code::Unavailable,
        Code::Internal,
        Code::ResourceExhausted,
        Code::Cancelled,
    ] {
        assert!(
            !process::stop_confirmed(Err(Status::new(code, "x"))),
            "{code:?}"
        );
    }
}

#[tokio::test]
async fn the_guest_confirms_a_process_ended_before_the_guest_is_sealed() {
    let (f, id, _feed, mut out, guest) = running().await;
    f.probe.stop_hold.store(true, Ordering::SeqCst);
    let release = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        // The host has asked, and has not yet gone on to seal.
        assert_eq!(*f.probe.process_stops.lock().unwrap(), [1]);
        assert!(!f.probe.seal_entered.load(Ordering::SeqCst));
        f.probe.stop_hold.store(false, Ordering::SeqCst);
    };
    let (sealed, ()) = tokio::join!(f.seal(&id, "next"), release);
    sealed.unwrap();
    assert!(f.probe.seal_entered.load(Ordering::SeqCst));
    assert_eq!(
        next(&mut out).await.unwrap().unwrap_err().code(),
        Code::Aborted
    );
    guest_stream_ended(&guest).await;
}

#[tokio::test]
async fn a_process_the_guest_did_not_confirm_blocks_seal_and_stop_until_the_vm_ends() {
    for how in ["seal", "stop"] {
        let (f, id, _feed, _out, _guest) = running().await;
        f.probe.stop_unconfirmed.store(true, Ordering::SeqCst);
        let error = match how {
            "seal" => f.seal(&id, "next").await.map(drop),
            _ => f.stop(&id).await.map(drop),
        }
        .unwrap_err();
        assert_eq!(error.code(), Code::Internal, "{how}");
        assert!(error.message().contains("confirming"), "{how}");
        // The guest was neither sealed nor powered off over a process that may still run.
        assert!(!f.probe.seal_entered.load(Ordering::SeqCst), "{how}");
        assert_eq!(f.probe.shutdowns.load(Ordering::SeqCst), 0, "{how}");
        assert_eq!(state_of(&f, &id), MachineState::CleanupFailed as i32);
        // A destroy that cannot end the VM keeps the uncertainty; one that does settles it.
        f.probe.stop_fails.store(true, Ordering::SeqCst);
        assert_eq!(
            f.destroy(&id).await.unwrap().state,
            MachineState::CleanupFailed as i32
        );
        f.probe.stop_fails.store(false, Ordering::SeqCst);
        assert_eq!(
            f.destroy(&id).await.unwrap().state,
            MachineState::Destroyed as i32
        );
        assert_eq!(f.probe.live.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn a_process_without_a_seen_start_stays_uncertain_unless_the_vm_ended() {
    // Never announced: nothing to confirm, so the machine is not stopped over it.
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let (opened, stopped) = tokio::join!(open_unannounced(&f, start(&id)), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        f.stop(&id).await
    });
    assert_eq!(opened.err().unwrap().code(), Code::Aborted);
    assert_eq!(stopped.unwrap_err().code(), Code::Internal);
    assert!(f.probe.process_stops.lock().unwrap().is_empty());
    assert_eq!(f.probe.shutdowns.load(Ordering::SeqCst), 0);
    assert_eq!(state_of(&f, &id), MachineState::CleanupFailed as i32);

    // The VM ended meanwhile: that settles it.
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let (opened, stopped) = tokio::join!(open_unannounced(&f, start(&id)), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        f.probe.exited.store(true, Ordering::SeqCst);
        f.stop(&id).await
    });
    assert!(opened.is_err());
    assert_eq!(stopped.unwrap().state, MachineState::Stopped as i32);

    // Announced after the machine began stopping, within the wait: confirmed by the guest.
    let f = fixture(&[], 1);
    let id = f.start("r1", "").await.unwrap().machine_id;
    let late = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let waiting = f.probe.guest_processes.lock().unwrap();
        waiting[0]
            .events
            .try_send(Ok(guest::ProcessEvent {
                event: Some(guest::process_event::Event::Started(guest::Started {
                    id: 9,
                })),
            }))
            .unwrap();
    };
    let (opened, stopped, ()) = tokio::join!(
        open_unannounced(&f, start(&id)),
        async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            f.stop(&id).await
        },
        late
    );
    assert_eq!(opened.err().unwrap().code(), Code::Aborted);
    assert_eq!(stopped.unwrap().state, MachineState::Stopped as i32);
    assert_eq!(*f.probe.process_stops.lock().unwrap(), [9]);
}

#[tokio::test]
async fn a_guest_that_lost_its_connection_leaves_the_process_unconfirmed() {
    let (f, id, _feed, mut out, guest) = running().await;
    // The guest cannot answer the stop, and its VM is alive.
    f.probe.stop_unconfirmed.store(true, Ordering::SeqCst);
    drop(guest);
    f.probe.process_streams.lock().unwrap().clear();
    assert_eq!(
        next(&mut out).await.unwrap().unwrap_err().code(),
        Code::Unavailable
    );
    let error = f.seal(&id, "next").await.unwrap_err();
    assert_eq!(error.code(), Code::Internal);
    assert!(!f.probe.seal_entered.load(Ordering::SeqCst));
}

async fn isolation_asked(f: &Fixture) -> bool {
    let id = f.start("r1", "").await.unwrap().machine_id;
    open(f, start(&id)).await.unwrap();
    let mut guest = taken(f);
    let guest::run_input::Input::Start(run) = from_host(&mut guest).await else {
        panic!("the guest is first asked to start");
    };
    run.guest_statistics
}

#[tokio::test]
async fn only_an_image_machine_is_isolated_and_only_when_the_host_enables_it() {
    let f = fixture(&[], 1);
    f.probe.image_processes.store(true, Ordering::SeqCst);
    assert!(!isolation_asked(&f).await);
    let f = with_statistics(fixture(&[], 1));
    assert!(!isolation_asked(&f).await, "a system disk has no workspace");
    let f = with_statistics(fixture(&[], 1));
    f.probe.image_processes.store(true, Ordering::SeqCst);
    assert!(isolation_asked(&f).await);
}
