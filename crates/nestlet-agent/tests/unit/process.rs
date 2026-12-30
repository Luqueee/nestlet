use super::*;
use std::sync::atomic::AtomicU64;

pub(super) static SIGNALS: AtomicU64 = AtomicU64::new(0);

#[tokio::test]
async fn terminal_has_foreground_group_and_ctrl_c() {
    let mut command = Command::new("/bin/cat");
    let master = terminal(
        &mut command,
        &nestlet_protocol::v3::TerminalSize { rows: 24, cols: 80 },
    )
    .unwrap();
    let mut child = command.spawn().unwrap();
    drop(command);
    let master = pipe(master).unwrap();
    let fd = master.get_ref().as_raw_fd();
    let mut mode = std::mem::MaybeUninit::<libc::termios>::uninit();
    assert_eq!(unsafe { libc::tcgetattr(fd, mode.as_mut_ptr()) }, 0);
    let mut mode = unsafe { mode.assume_init() };
    mode.c_lflag &= !libc::ECHO;
    assert_eq!(unsafe { libc::tcsetattr(fd, libc::TCSANOW, &mode) }, 0);
    write_pipe(&master, b"ready\n").await.unwrap();
    let output = tokio::time::timeout(Duration::from_secs(3), read_pipe(&master))
        .await
        .expect("cat did not read its controlling terminal")
        .unwrap();
    assert_eq!(output, b"ready\r\n");
    resize(
        master.get_ref().as_raw_fd(),
        &nestlet_protocol::v3::TerminalSize { rows: 33, cols: 99 },
    )
    .unwrap();
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { libc::ioctl(master.get_ref().as_raw_fd(), libc::TIOCGWINSZ, &mut size) },
        0
    );
    assert_eq!((size.ws_row, size.ws_col), (33, 99));
    write_pipe(&master, b"\x03").await.unwrap();
    let status = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let _ = child.kill();
        let _ = child.wait();
        panic!("Ctrl-C did not stop the terminal foreground process")
    });
    assert_eq!(status.signal(), Some(libc::SIGINT));
}

#[tokio::test]
async fn captured_output_preserves_streams_and_exit() {
    let processes = Arc::new(Processes::default());
    let mut stream = processes
        .start(request(
            &["/bin/sh", "-c", "printf out; printf err >&2; exit 7"],
            "/",
        ))
        .await
        .unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut exit = None;
    while let Some(item) = stream.recv().await {
        match item.unwrap().event.unwrap() {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => stderr.extend(bytes),
            Event::Exited(value) => exit = value.outcome,
            Event::Started(_) => {}
            other => panic!("unexpected event {other:?}"),
        }
    }
    assert_eq!(stdout, b"out");
    assert_eq!(stderr, b"err");
    assert!(matches!(exit, Some(v3::exited::Outcome::Code(7))));
}

#[tokio::test]
async fn timed_out_spawn_keeps_ownership_until_child_is_returned() {
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let task = tokio::task::spawn_blocking(move || {
        blocked.recv().unwrap();
        Command::new("/bin/true").spawn()
    });
    let (ack, result) = oneshot::channel();
    let cleanup = tokio::spawn(finish_workspace_spawn(
        task,
        tokio::time::Instant::now() + Duration::from_millis(20),
        ack,
    ));
    let error = result.await.unwrap().unwrap_err();
    assert_eq!(error.code(), tonic::Code::Unavailable);
    assert!(error.message().contains("uncertain"));
    assert!(!cleanup.is_finished());
    release.send(()).unwrap();
    assert!(cleanup.await.unwrap().is_none());
}

#[tokio::test]
async fn timed_out_workspace_spawn_reaps_the_late_owned_child() {
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let (pid_tx, pid_rx) = std::sync::mpsc::channel();
    let task = tokio::task::spawn_blocking(move || {
        blocked.recv().unwrap();
        let child = Command::new("/bin/true").spawn()?;
        pid_tx.send(child.id()).unwrap();
        Ok(child)
    });
    let (ack, result) = oneshot::channel();
    let cleanup = tokio::spawn(finish_workspace_spawn(
        task,
        tokio::time::Instant::now() + Duration::from_millis(20),
        ack,
    ));
    let error = result.await.unwrap().unwrap_err();
    assert_eq!(error.code(), tonic::Code::Unavailable);
    assert!(error.message().contains("uncertain"));
    release.send(()).unwrap();
    assert!(cleanup.await.unwrap().is_none());
    let pid = pid_rx.recv().unwrap();
    assert!(observed(pid).is_err_and(|e| e.raw_os_error() == Some(libc::ECHILD)));
}

#[tokio::test]
async fn uncertain_cleanup_does_not_wait_unbounded_and_retains_child() {
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let pid = child.id();
    tokio::time::timeout(
        Duration::from_secs(1),
        terminate_uncertain(child, Duration::from_millis(20)),
    )
    .await
    .unwrap();
    assert!(!observed(pid).unwrap());
    drop(stdin);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if observed(pid).is_err_and(|e| e.raw_os_error() == Some(libc::ECHILD)) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("background wait did not reap child");
}

#[tokio::test]
async fn abandoned_full_queue_releases_capacity_and_ends_without_false_exit() {
    let processes = Arc::new(Processes::default());
    let mut held = Vec::new();
    {
        let mut running = processes.running.lock().unwrap();
        for id in 100..100 + MAX_PROCESSES as u64 - 1 {
            let (sender, receiver) = mpsc::channel(1);
            running.insert(id, sender);
            held.push(receiver);
        }
    }
    let mut events = processes
        .start(request(&["/usr/bin/seq", "1000000"], "/"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while processes.running.lock().unwrap().contains_key(&1) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("terminal delivery retained the slot");
    let mut replacement = processes.start(request(&["/bin/true"], "/")).await.unwrap();
    assert!(matches!(
        replacement.recv().await.unwrap().unwrap().event,
        Some(Event::Started(_))
    ));
    tokio::time::sleep(DRAIN + Duration::from_millis(100)).await;
    let mut output = Vec::new();
    let mut failed = false;
    while let Some(item) = events.recv().await {
        match item.unwrap().event.unwrap() {
            Event::Started(_) => {}
            Event::Stdout(bytes) => output.extend(bytes),
            Event::OutputFailure(message) => {
                assert!(message.contains("too slow"), "{message}");
                failed = true;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(failed);
    assert!(!output.is_empty());
    let mut expected = String::new();
    for number in 1.. {
        expected.push_str(&format!("{number}\n"));
        if expected.len() >= output.len() {
            break;
        }
    }
    assert_eq!(output, &expected.as_bytes()[..output.len()]);
    drop(held);
}

#[tokio::test]
async fn pending_streams_are_bounded_and_release_capacity() {
    let processes = Arc::new(Processes::default());
    let mut streams = Vec::new();
    for _ in 0..MAX_PROCESSES {
        let mut stream = processes.start(request(&["/bin/true"], "/")).await.unwrap();
        assert!(matches!(
            stream.recv().await.unwrap().unwrap().event,
            Some(Event::Started(_))
        ));
        streams.push(stream);
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while !processes.running.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("executions retained their slots");
    assert_eq!(
        processes
            .start(request(&["/bin/true"], "/"))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::ResourceExhausted
    );
    drop(streams.pop());
    assert!(processes.start(request(&["/bin/true"], "/")).await.is_ok());
}

#[tokio::test]
async fn blocked_spawn_does_not_block_controller_and_cancelled_start_is_cleaned() {
    let processes = Arc::new(Processes::default());
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *processes.spawn_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let pending = {
        let processes = Arc::clone(&processes);
        tokio::spawn(async move { processes.start(request(&["/bin/true"], "/")).await })
    };
    entered_rx.await.unwrap();
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    let mut other = tokio::time::timeout(
        Duration::from_secs(1),
        processes.start(request(&["/bin/sh", "-c", "sleep 1"], "/")),
    )
    .await
    .expect("blocked spawn stalled another start")
    .unwrap();
    let other_id = match other.recv().await.unwrap().unwrap().event {
        Some(Event::Started(started)) => started.id,
        event => panic!("unexpected {event:?}"),
    };
    let stopped = tokio::time::timeout(Duration::from_secs(4), processes.stop(other_id))
        .await
        .expect("blocked spawn stalled another stop")
        .unwrap();
    assert!(stopped.confirmed);
    assert!(processes.running.lock().unwrap().contains_key(&1));
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while processes.running.lock().unwrap().contains_key(&1) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancelled start retained its reservation");
}

#[tokio::test]
async fn cancelled_before_started_requests_owned_cleanup_without_host_signals() {
    let processes = Arc::new(Processes::default());
    let events = processes.start(request(&["/bin/true"], "/")).await.unwrap();
    drop(events);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if processes.running.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled process was not reaped");
    // Alone, this cleanup signals exactly once; `>= 2` only held when other tests ran first.
    assert!(SIGNALS.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn stalled_consumer_does_not_block_stop() {
    let processes = Arc::new(Processes::default());
    let mut events = processes
        .start(request(&["/usr/bin/seq", "1000000"], "/"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let closed = processes
                .running
                .lock()
                .unwrap()
                .get(&1)
                .is_none_or(|sender| sender.is_closed());
            if closed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("stalled output did not end observation");
    let result = tokio::time::timeout(Duration::from_secs(1), processes.stop(1))
        .await
        .expect("stop blocked behind output delivery");
    assert!(result.is_err());
    let mut output = 0;
    loop {
        match events.recv().await.unwrap().unwrap().event.unwrap() {
            Event::Started(_) => {}
            Event::Stdout(bytes) => output += bytes.len(),
            Event::OutputFailure(message) => {
                assert!(message.contains("too slow"), "{message}");
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(output > 0);
    tokio::time::timeout(Duration::from_secs(1), async {
        while !processes.running.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("execution slot was not released");
}

#[tokio::test]
async fn inherited_pipe_reports_incomplete_output_with_bounded_drain() {
    let dir = std::env::temp_dir().join(format!("nestlet-pipe-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let marker = dir.join("descendant-finished");
    let marker_arg = marker.to_str().unwrap();
    let processes = Arc::new(Processes::default());
    let mut events = processes
        .start(request(
            &[
                "/bin/sh",
                "-c",
                "(sleep 2; : > \"$1\") & exit 0",
                "fixture",
                marker_arg,
            ],
            "/",
        ))
        .await
        .unwrap();
    assert!(matches!(
        events.recv().await.unwrap().unwrap().event,
        Some(Event::Started(_))
    ));
    let started = tokio::time::Instant::now();
    match tokio::time::timeout(Duration::from_secs(4), events.recv())
        .await
        .expect("pipe drain was not bounded")
        .unwrap()
        .unwrap()
        .event
        .unwrap()
    {
        // The host recognizes this text.
        Event::OutputFailure(message) => {
            assert_eq!(message, "output incomplete: inherited pipe remained open");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(started.elapsed() >= DRAIN);
    tokio::time::timeout(Duration::from_secs(4), async {
        while !marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("owned descendant did not finish naturally");
    std::fs::remove_file(marker).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

/// The standard output and exit of a process, which must arrive within five seconds.
async fn outcome(processes: Processes, start: v3::StartRequest) -> (Vec<u8>, v3::exited::Outcome) {
    let processes = Arc::new(processes);
    let mut events = processes.start(start).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut stdout = Vec::new();
        loop {
            match events.recv().await.unwrap().unwrap().event.unwrap() {
                Event::Started(_) => {}
                Event::Stdout(bytes) => stdout.extend(bytes),
                Event::Exited(exit) => break (stdout, exit.outcome.unwrap()),
                other => panic!("unexpected {other:?}"),
            }
        }
    })
    .await
    .expect("the result waited for the periodic check")
}

/// Longer than `outcome` waits, so only an exit notification can deliver the result in time.
fn long_tick() -> Processes {
    Processes {
        tick: Some(Duration::from_secs(60)),
        ..Default::default()
    }
}

const CLOSES_OUTPUT_THEN_EXITS: &str = "printf out; exec >&- 2>&-; sleep 0.2; exit 7";

#[tokio::test]
async fn an_exit_at_once_does_not_wait_for_the_tick() {
    let mut start = request(&["/bin/true"], "/");
    // No pipes, so no end of output wakes the loop.
    start.ignore_output = true;
    let (_, exit) = outcome(long_tick(), start).await;
    assert_eq!(exit, v3::exited::Outcome::Code(0));
}

#[tokio::test]
async fn an_exit_after_the_output_closed_does_not_wait_for_the_tick() {
    let start = request(&["/bin/sh", "-c", CLOSES_OUTPUT_THEN_EXITS], "/");
    let (stdout, exit) = outcome(long_tick(), start).await;
    assert_eq!(stdout, b"out");
    assert_eq!(exit, v3::exited::Outcome::Code(7));
}

#[tokio::test]
async fn without_a_pidfd_the_tick_reports_the_exit() {
    let processes = Processes {
        without_pidfd: true,
        ..Default::default()
    };
    let start = request(&["/bin/sh", "-c", CLOSES_OUTPUT_THEN_EXITS], "/");
    let (stdout, exit) = outcome(processes, start).await;
    assert_eq!(stdout, b"out");
    assert_eq!(exit, v3::exited::Outcome::Code(7));
}

/// A command run as `exec` does, whose client closes its input at once.
async fn exec(argv: &[&str]) -> ProcessStream {
    use tonic::codec::{Codec, ProstCodec};
    let decoder = ProstCodec::<v3::RunInput, v3::RunInput>::default().decoder();
    let input = tonic::Streaming::new_empty(decoder, tonic::body::empty_body());
    Arc::new(Processes::default())
        .run_guest(request(argv, "/"), None, false, None, input)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_process_that_closes_its_input_keeps_running_and_its_exit() {
    use tonic::codec::{Codec, EncodeBody, ProstCodec};
    let mut codec = ProstCodec::<v3::RunInput, v3::RunInput>::default();
    // More than the pipe holds, and it never ends.
    let endless = tokio_stream::iter(std::iter::repeat_with(|| v3::RunInput {
        input: Some(v3::run_input::Input::Stdin(vec![0; FRAME])),
    }));
    let endless = tokio_stream::StreamExt::map(endless, Ok);
    let body = EncodeBody::new_client(codec.encoder(), endless, None, None);
    let input = tonic::Streaming::new_request(codec.decoder(), body, None, None);
    let argv = ["/bin/sh", "-c", "exec <&-; sleep 0.3; echo end; exit 7"];
    let mut events = Arc::new(Processes::default())
        .run_guest(request(&argv, "/"), None, true, None, input)
        .await
        .unwrap();
    let mut output = Vec::new();
    let exit = loop {
        match events.recv().await.unwrap().unwrap().event.unwrap() {
            Event::Started(_) => {}
            Event::Stdout(bytes) => output.extend(bytes),
            Event::Exited(exit) => break exit.outcome.unwrap(),
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(output, b"end\n");
    assert_eq!(exit, v3::exited::Outcome::Code(7));
}

#[tokio::test]
async fn a_slow_client_gets_the_whole_output_and_the_exit() {
    // About 1 KiB more than the 15 free slots of the event queue hold. The rest fits even in the
    // small pipes of a busy system, so the command exits while its client is not reading.
    let mut events = exec(&["/bin/sh", "-c", "head -c 124000 /dev/zero; exit 7"]).await;
    tokio::time::sleep(DRAIN * 2).await;
    let mut output = 0;
    let exit = loop {
        match events.recv().await.unwrap().unwrap().event.unwrap() {
            Event::Started(_) => {}
            Event::Stdout(bytes) => output += bytes.len(),
            Event::Exited(exit) => break exit.outcome.unwrap(),
            other => panic!("unexpected {other:?} after {output} bytes"),
        }
    };
    assert_eq!(output, 124_000);
    assert_eq!(exit, v3::exited::Outcome::Code(7));
}

#[tokio::test]
async fn a_slow_client_does_not_keep_an_endless_background_writer_attached() {
    let mut events = exec(&["/bin/sh", "-c", "yes & exit 0"]).await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match events.recv().await.unwrap().unwrap().event.unwrap() {
                Event::Started(_) => {}
                Event::Stdout(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                Event::OutputFailure(message) => {
                    assert!(message.contains("incomplete"), "{message}");
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    })
    .await
    .expect("completion was not bounded");
}

fn request(argv: &[&str], cwd: &str) -> v3::StartRequest {
    v3::StartRequest {
        argv: argv.iter().map(|arg| (*arg).into()).collect(),
        cwd: Some(cwd.into()),
        env: vec![],
        ignore_output: false,
        root: v3::ProcessRoot::Guest as i32,
        user: None,
        proxy_env: vec![],
    }
}

#[tokio::test]
async fn invalid_context_is_a_start_error() {
    let processes = Arc::new(Processes::default());
    let mut missing_cwd = request(&["/bin/true"], "/");
    missing_cwd.cwd = None;
    assert_eq!(
        processes.start(missing_cwd).await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
    assert_eq!(
        processes.start(request(&[], "/")).await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
    assert_eq!(
        processes
            .start(request(&["/no-such-nestlet-executable"], "/"))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
    assert_eq!(
        processes
            .start(request(&["/bin/true"], "/no-such-nestlet-directory"))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
}

#[tokio::test]
async fn ignored_output_and_signal_exit_are_distinct() {
    let processes = Arc::new(Processes::default());
    let mut start = request(
        &[
            "/bin/sh",
            "-c",
            "printf ignored; printf ignored >&2; kill -TERM $$",
        ],
        "/",
    );
    start.ignore_output = true;
    let mut events = processes.start(start).await.unwrap();
    assert!(matches!(
        events.recv().await.unwrap().unwrap().event,
        Some(Event::Started(_))
    ));
    match events.recv().await.unwrap().unwrap().event.unwrap() {
        Event::Exited(exit) => assert_eq!(
            exit.outcome,
            Some(v3::exited::Outcome::Signal(libc::SIGTERM))
        ),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn normal_children_produce_correlated_binary_output_and_exit() {
    let processes = Arc::new(Processes::default());
    let mut first = processes
        .start(request(
            &[
                "/bin/sh",
                "-c",
                "printf '\\377\\000a'; printf err >&2; exit 7",
            ],
            "/",
        ))
        .await
        .unwrap();
    let mut second = processes.start(request(&["/bin/true"], "/")).await.unwrap();
    let first_id = match first.recv().await.unwrap().unwrap().event.unwrap() {
        Event::Started(started) => started.id,
        other => panic!("unexpected {other:?}"),
    };
    let second_id = match second.recv().await.unwrap().unwrap().event.unwrap() {
        Event::Started(started) => started.id,
        other => panic!("unexpected {other:?}"),
    };
    assert_ne!(first_id, second_id);
    let mut out = Vec::new();
    let mut err = Vec::new();
    loop {
        match first.recv().await.unwrap().unwrap().event.unwrap() {
            Event::Stdout(bytes) => out.extend(bytes),
            Event::Stderr(bytes) => err.extend(bytes),
            Event::Exited(exit) => {
                assert_eq!(exit.outcome, Some(v3::exited::Outcome::Code(7)));
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(out, [255, 0, b'a']);
    assert_eq!(err, b"err");
    match second.recv().await.unwrap().unwrap().event.unwrap() {
        Event::Exited(exit) => assert_eq!(exit.outcome, Some(v3::exited::Outcome::Code(0))),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn group_membership_ignores_the_leader_and_finds_descendants() {
    use std::os::unix::process::CommandExt;
    let mut alone = Command::new("/bin/sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = alone.id();
    assert!(!group_has_other_members(pid));
    alone.kill().unwrap();
    // The killed leader stays unreaped as a zombie and must not count.
    while observed(pid).is_ok_and(|exited| !exited) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!group_has_other_members(pid));
    alone.wait().unwrap();

    let mut parent = Command::new("/bin/sh")
        .args(["-c", "sleep 30 & wait"])
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = parent.id();
    let started = std::time::Instant::now();
    while !group_has_other_members(pid) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "no descendant found"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(unsafe { libc::kill(-(pid as i32), libc::SIGKILL) }, 0);
    parent.wait().unwrap();
}
