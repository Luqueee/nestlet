use super::*;

pub(super) static SIGNALS: AtomicU64 = AtomicU64::new(0);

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
    assert!(SIGNALS.load(Ordering::SeqCst) >= 2);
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
        Event::OutputFailure(message) => assert!(message.contains("incomplete"), "{message}"),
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

fn request(argv: &[&str], cwd: &str) -> v1::StartRequest {
    v1::StartRequest {
        argv: argv.iter().map(|arg| (*arg).into()).collect(),
        cwd: cwd.into(),
        env: vec![],
        ignore_output: false,
    }
}

#[tokio::test]
async fn invalid_context_is_a_start_error() {
    let processes = Arc::new(Processes::default());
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
            Some(v1::exited::Outcome::Signal(libc::SIGTERM))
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
                assert_eq!(exit.outcome, Some(v1::exited::Outcome::Code(7)));
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(out, [255, 0, b'a']);
    assert_eq!(err, b"err");
    match second.recv().await.unwrap().unwrap().event.unwrap() {
        Event::Exited(exit) => assert_eq!(exit.outcome, Some(v1::exited::Outcome::Code(0))),
        other => panic!("unexpected {other:?}"),
    }
}
