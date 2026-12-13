use super::*;
use std::time::Instant;

fn request(argv: &[&str], cwd: &str) -> v3::StartRequest {
    v3::StartRequest {
        root: v3::ProcessRoot::Guest as i32,
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        cwd: Some(cwd.to_owned()),
        ..Default::default()
    }
}

struct Run {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit: Option<v3::exited::Outcome>,
    failure: Option<String>,
}

async fn collect(mut stream: ProcessStream) -> Run {
    let mut run = Run {
        stdout: Vec::new(),
        stderr: Vec::new(),
        exit: None,
        failure: None,
    };
    while let Some(item) = stream.recv().await {
        match item.unwrap().event.unwrap() {
            Event::Stdout(bytes) => run.stdout.extend(bytes),
            Event::Stderr(bytes) => run.stderr.extend(bytes),
            Event::Exited(value) => run.exit = value.outcome,
            Event::OutputFailure(message) => run.failure = Some(message),
            Event::Started(_) => {}
        }
    }
    run
}

async fn started_id(stream: &mut ProcessStream) -> u64 {
    match stream.recv().await.unwrap().unwrap().event.unwrap() {
        Event::Started(started) => started.id,
        other => panic!("expected Started, got {other:?}"),
    }
}

#[tokio::test]
async fn output_streams_and_the_exit_code_are_reported() {
    let processes = Arc::new(Processes::default());
    let stream = processes
        .start(request(
            &["/bin/sh", "-c", "printf out; printf err >&2; exit 7"],
            "/",
        ))
        .await
        .unwrap();
    let run = collect(stream).await;
    assert_eq!(run.stdout, b"out");
    assert_eq!(run.stderr, b"err");
    assert!(matches!(run.exit, Some(v3::exited::Outcome::Code(7))));
    assert!(run.failure.is_none());
}

#[tokio::test]
async fn a_process_killed_by_a_signal_reports_the_signal() {
    let processes = Arc::new(Processes::default());
    let stream = processes
        .start(request(&["/bin/sh", "-c", "kill -9 $$"], "/"))
        .await
        .unwrap();
    assert!(matches!(
        collect(stream).await.exit,
        Some(v3::exited::Outcome::Signal(9))
    ));
}

#[tokio::test]
async fn the_environment_is_exactly_what_the_request_sets_and_cwd_applies() {
    let processes = Arc::new(Processes::default());
    let mut start = request(&["/usr/bin/env"], "/");
    start.env.push(v3::Env {
        key: "NESTLET_TEST".into(),
        value: "yes".into(),
    });
    let run = collect(processes.start(start).await.unwrap()).await;
    assert_eq!(run.stdout, b"NESTLET_TEST=yes\n");
    let run = collect(
        processes
            .start(request(&["/bin/pwd", "-P"], "/usr/bin"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(run.stdout, b"/usr/bin\n");
}

#[tokio::test]
async fn ignored_output_is_not_delivered() {
    let processes = Arc::new(Processes::default());
    let mut start = request(&["/bin/echo", "hidden"], "/");
    start.ignore_output = true;
    let run = collect(processes.start(start).await.unwrap()).await;
    assert!(run.stdout.is_empty() && run.stderr.is_empty());
    assert!(matches!(run.exit, Some(v3::exited::Outcome::Code(0))));
}

#[tokio::test]
async fn invalid_requests_and_start_failures_are_rejected() {
    let processes = Arc::new(Processes::default());
    for start in [
        request(&[], "/"),
        request(&[""], "/"),
        request(&["/bin/echo"], ""),
    ] {
        let error = processes.start(start).await.unwrap_err();
        assert_eq!(error.code(), tonic::Code::InvalidArgument);
    }
    let error = processes
        .start(request(&["/nonexistent/program"], "/"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::InvalidArgument);
    assert!(error.message().contains("start failed"));
    assert!(processes.running.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stop_terminates_the_process_and_is_confirmed() {
    let processes = Arc::new(Processes::default());
    let mut stream = processes
        .start(request(&["/bin/sleep", "30"], "/"))
        .await
        .unwrap();
    let id = started_id(&mut stream).await;
    let began = Instant::now();
    assert!(processes.stop(id).await.unwrap().confirmed);
    let run = collect(stream).await;
    assert!(matches!(run.exit, Some(v3::exited::Outcome::Signal(15))));
    assert!(began.elapsed() < Duration::from_secs(5));
    assert!(processes.running.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stop_kills_a_process_that_ignores_termination_and_its_descendants() {
    let processes = Arc::new(Processes::default());
    let mut stream = processes
        .start(request(
            &["/bin/sh", "-c", "trap '' TERM; /bin/sleep 30 & wait"],
            "/",
        ))
        .await
        .unwrap();
    let id = started_id(&mut stream).await;
    // Let the shell install its trap and start the descendant.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let began = Instant::now();
    assert!(processes.stop(id).await.unwrap().confirmed);
    let run = collect(stream).await;
    assert!(matches!(run.exit, Some(v3::exited::Outcome::Signal(9))));
    assert!(began.elapsed() < Duration::from_secs(6));
    assert!(run.failure.is_none());
}

#[tokio::test]
async fn a_descendant_holding_the_output_open_is_reported_not_waited_for() {
    let processes = Arc::new(Processes::default());
    let began = Instant::now();
    let stream = processes
        .start(request(&["/bin/sh", "-c", "/bin/sleep 30 & exit 0"], "/"))
        .await
        .unwrap();
    let run = collect(stream).await;
    assert_eq!(
        run.failure.as_deref(),
        Some("output incomplete: inherited pipe remained open")
    );
    assert!(began.elapsed() < Duration::from_secs(5));
    // The leftover descendant is a member of the (reaped) leader's group no longer
    // reachable by the agent; clean it up so the test leaves nothing behind.
    let _ = Command::new("/usr/bin/pkill")
        .args(["-f", "sleep 30"])
        .status();
}

#[test]
fn the_unreaped_leader_and_zombies_are_not_other_group_members() {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "/bin/sleep 30 & exit 0"])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().unwrap();
    let leader = child.id();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !observed(leader).unwrap() {
        assert!(Instant::now() < deadline, "leader did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The leader has exited and is unreaped; its descendant still lives.
    assert!(group_has_other_members(leader));
    signal_group(leader, libc::SIGKILL).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while group_has_other_members(leader) {
        assert!(Instant::now() < deadline, "descendant did not disappear");
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait().unwrap();
}
