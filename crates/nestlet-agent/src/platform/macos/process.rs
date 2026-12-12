use std::io::Read;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use nestlet_protocol::v3::{self, process_event::Event};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;

use crate::process::{ProcessStream, Processes, QUEUE, event};

impl Processes {
    #[cfg(target_os = "macos")]
    pub(crate) async fn start(
        self: &Arc<Self>,
        request: v3::StartRequest,
    ) -> Result<ProcessStream, Box<Status>> {
        self.start_macos(request).await
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    async fn start_macos(
        self: &Arc<Self>,
        request: v3::StartRequest,
    ) -> Result<ProcessStream, Box<Status>> {
        if request.argv.is_empty()
            || request.argv[0].is_empty()
            || request.cwd.as_deref().unwrap_or("").is_empty()
        {
            return Err(Status::invalid_argument("argv and cwd are required").into());
        }
        let (id, permit, mut requests) = self.register()?;
        let mut command = Command::new(&request.argv[0]);
        command
            .args(&request.argv[1..])
            .current_dir(request.cwd.unwrap())
            .env_clear()
            .stdin(Stdio::null())
            .process_group(0);
        for entry in request.env {
            command.env(entry.key, entry.value);
        }
        if request.ignore_output {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        } else {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.running.lock().unwrap().remove(&id);
                return Err(Status::invalid_argument(format!("start failed: {error}")).into());
            }
        };
        let pid = child.id() as libc::pid_t;
        let (events, receiver) = mpsc::channel(QUEUE + 1);
        let terminal = events.clone().reserve_owned().await.expect("empty queue");
        events
            .try_send(Ok(event(Event::Started(v3::Started { id }))))
            .expect("empty queue");
        let (out_tx, mut out_rx) = oneshot::channel();
        let (err_tx, mut err_rx) = oneshot::channel();
        fn reader<R: Read + Send + 'static>(
            pipe: Option<R>,
            events: mpsc::Sender<Result<v3::ProcessEvent, Status>>,
            done: oneshot::Sender<()>,
            stdout: bool,
        ) {
            std::thread::spawn(move || {
                if let Some(mut pipe) = pipe {
                    let mut buf = [0; 16384];
                    loop {
                        match pipe.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                let data = buf[..n].to_vec();
                                let value = if stdout {
                                    Event::Stdout(data)
                                } else {
                                    Event::Stderr(data)
                                };
                                if events.blocking_send(Ok(event(value))).is_err() {
                                    break;
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    }
                }
                let _ = done.send(());
            });
        }
        reader(child.stdout.take(), events.clone(), out_tx, true);
        reader(child.stderr.take(), events.clone(), err_tx, false);
        let (exit_tx, mut exit_rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = exit_tx.send(child.wait());
        });
        let processes = Arc::clone(self);
        tokio::spawn(async move {
            let mut outcome = None;
            let mut out_done = false;
            let mut err_done = false;
            let mut stopping = false;
            let mut dropped = false;
            let mut deadline = None;
            let mut kill_at = None;
            let mut waiters = Vec::new();
            loop {
                if outcome.is_some() && out_done && err_done {
                    break;
                }
                tokio::select! {
                    result = &mut exit_rx, if outcome.is_none() => {
                        outcome = Some(result.ok().and_then(Result::ok));
                        if stopping {
                            unsafe { libc::killpg(pid, libc::SIGKILL); }
                            kill_at = None;
                        }
                        for reply in waiters.drain(..) { let _ = oneshot::Sender::send(reply, outcome.as_ref().unwrap().is_some()); }
                    }
                    _ = &mut out_rx, if !out_done => out_done = true,
                    _ = &mut err_rx, if !err_done => err_done = true,
                    _ = events.closed(), if !dropped => {
                        dropped = true;
                        stopping = true;
                        unsafe { libc::killpg(pid, libc::SIGKILL); }
                        kill_at = None;
                    }
                    Some(reply) = requests.recv() => {
                        if let Some(status) = &outcome { let _ = reply.send(status.is_some()); }
                        else {
                            waiters.push(reply);
                            if !stopping {
                                stopping = true;
                                unsafe { libc::killpg(pid, libc::SIGTERM); }
                                kill_at = Some(tokio::time::Instant::now() + Duration::from_secs(2));
                            }
                            if deadline.is_none() { deadline = Some(tokio::time::Instant::now() + Duration::from_secs(5)); }
                        }
                    }
                    _ = async { tokio::time::sleep_until(kill_at.unwrap()).await }, if kill_at.is_some() => {
                        unsafe { libc::killpg(pid, libc::SIGKILL); }
                        kill_at = None;
                    }
                    _ = async { tokio::time::sleep_until(deadline.unwrap()).await }, if deadline.is_some() => {
                        for reply in waiters.drain(..) { let _ = oneshot::Sender::send(reply, false); }
                        deadline = None;
                    }
                }
            }
            processes.running.lock().unwrap().remove(&id);
            while let Ok(reply) = requests.try_recv() {
                let _ = reply.send(outcome.as_ref().is_some_and(Option::is_some));
            }
            if let Some(Some(status)) = outcome {
                let outcome = status
                    .code()
                    .map(v3::exited::Outcome::Code)
                    .or_else(|| status.signal().map(v3::exited::Outcome::Signal));
                terminal.send(Ok(event(Event::Exited(v3::Exited { outcome }))));
            } else {
                terminal.send(Err(Status::internal("process wait failed")));
            }
        });
        Ok(ProcessStream {
            events: ReceiverStream::new(receiver),
            permit: Some(permit),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_stream::StreamExt;

    fn request(script: &str) -> v3::StartRequest {
        v3::StartRequest {
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cwd: Some("/".into()),
            ..Default::default()
        }
    }

    async fn started(stream: &mut ProcessStream) -> u64 {
        match stream.next().await.unwrap().unwrap().event.unwrap() {
            Event::Started(value) => value.id,
            other => panic!("expected started: {other:?}"),
        }
    }

    async fn collect(stream: &mut ProcessStream) -> (Vec<u8>, Vec<u8>, v3::exited::Outcome) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        while let Some(item) = stream.next().await {
            match item.unwrap().event.unwrap() {
                Event::Stdout(data) => out.extend(data),
                Event::Stderr(data) => err.extend(data),
                Event::Exited(value) => return (out, err, value.outcome.unwrap()),
                value => panic!("unexpected event: {value:?}"),
            }
        }
        panic!("missing exit")
    }

    #[tokio::test]
    async fn output_and_exit() {
        let p = Arc::new(Processes::default());
        let mut s = p
            .start_macos(request("echo out; echo err >&2; exit 3"))
            .await
            .unwrap();
        started(&mut s).await;
        let (out, err, exit) = collect(&mut s).await;
        assert_eq!(out, b"out\n");
        assert_eq!(err, b"err\n");
        assert_eq!(exit, v3::exited::Outcome::Code(3));
        assert!(p.running.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn ignored_output() {
        let p = Arc::new(Processes::default());
        let mut req = request("echo out; echo err >&2");
        req.ignore_output = true;
        let mut s = p.start_macos(req).await.unwrap();
        started(&mut s).await;
        let (out, err, exit) = collect(&mut s).await;
        assert!(out.is_empty() && err.is_empty());
        assert_eq!(exit, v3::exited::Outcome::Code(0));
    }

    #[tokio::test]
    async fn signal_and_environment() {
        let p = Arc::new(Processes::default());
        let mut req = request("echo ${FOO}-${HOME-unset}; kill -TERM $$");
        req.env.push(v3::Env {
            key: "FOO".into(),
            value: "bar".into(),
        });
        let mut s = p.start_macos(req).await.unwrap();
        started(&mut s).await;
        let (out, _, exit) = collect(&mut s).await;
        assert_eq!(out, b"bar-unset\n");
        assert_eq!(exit, v3::exited::Outcome::Signal(libc::SIGTERM));
    }

    #[tokio::test]
    async fn invalid_and_missing_program() {
        let p = Arc::new(Processes::default());
        let mut req = request("");
        req.argv.clear();
        assert_eq!(
            p.start_macos(req).await.unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        let mut req = request("");
        req.argv[0].clear();
        assert_eq!(
            p.start_macos(req).await.unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        let mut req = request("");
        req.cwd = Some(String::new());
        assert_eq!(
            p.start_macos(req).await.unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        let mut req = request("");
        req.argv[0] = "/nonexistent/nestlet-program".into();
        assert_eq!(
            p.start_macos(req).await.unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        assert!(p.running.lock().unwrap().is_empty());
    }

    async fn ready_pid(s: &mut ProcessStream) -> i32 {
        match s.next().await.unwrap().unwrap().event.unwrap() {
            Event::Stdout(bytes) => String::from_utf8(bytes).unwrap().trim().parse().unwrap(),
            other => panic!("expected pid: {other:?}"),
        }
    }

    #[tokio::test]
    async fn stop_and_descendant() {
        let p = Arc::new(Processes::default());
        let mut s = p
            .start_macos(request("sleep 30 & echo $!; wait"))
            .await
            .unwrap();
        let id = started(&mut s).await;
        let child = ready_pid(&mut s).await;
        assert!(
            tokio::time::timeout(Duration::from_secs(2), p.stop(id))
                .await
                .unwrap()
                .unwrap()
                .confirmed
        );
        assert!(matches!(
            collect(&mut s).await.2,
            v3::exited::Outcome::Signal(_)
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let output = Command::new("ps")
                    .args(["-o", "stat=", "-p", &child.to_string()])
                    .output()
                    .unwrap();
                let state = String::from_utf8_lossy(&output.stdout);
                if !output.status.success() || state.trim_start().starts_with('Z') {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn stop_escalates() {
        let p = Arc::new(Processes::default());
        let mut s = p
            .start_macos(request("trap '' TERM; echo $$; sleep 30"))
            .await
            .unwrap();
        let id = started(&mut s).await;
        ready_pid(&mut s).await;
        let before = tokio::time::Instant::now();
        assert!(p.stop(id).await.unwrap().confirmed);
        assert!(before.elapsed() >= Duration::from_secs(2));
        assert!(before.elapsed() < Duration::from_secs(5));
        assert_eq!(
            collect(&mut s).await.2,
            v3::exited::Outcome::Signal(libc::SIGKILL)
        );
    }

    #[tokio::test]
    async fn slow_consumer_receives_all_output() {
        let p = Arc::new(Processes::default());
        let mut s = p
            .start_macos(request("head -c 1048576 /dev/zero"))
            .await
            .unwrap();
        started(&mut s).await;
        let mut size = 0;
        loop {
            tokio::time::sleep(Duration::from_millis(1)).await;
            match s.next().await.unwrap().unwrap().event.unwrap() {
                Event::Stdout(data) => {
                    assert!(data.len() <= 16384);
                    size += data.len();
                }
                Event::Exited(exit) => {
                    assert_eq!(exit.outcome, Some(v3::exited::Outcome::Code(0)));
                    break;
                }
                event => panic!("unexpected event: {event:?}"),
            }
        }
        assert_eq!(size, 1048576);
    }

    #[tokio::test]
    async fn dropped_stream_reaps_child() {
        let p = Arc::new(Processes::default());
        let mut s = p
            .start_macos(request("echo $$; exec sleep 30"))
            .await
            .unwrap();
        started(&mut s).await;
        let pid = ready_pid(&mut s).await;
        drop(s);
        tokio::time::timeout(Duration::from_secs(5), async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}
