use std::io::{self, Read, Write};
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;

use super::{
    client::Client,
    terminal::{self, Terminal},
};
use crate::host_grpc::wire;

const QUEUE: usize = 4;
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);
const ATTACH_TIMEOUT: Duration = Duration::from_secs(15);
type Error = Box<dyn std::error::Error>;

fn error(message: &'static str) -> Error {
    io::Error::other(message).into()
}

pub(super) async fn run(
    mut client: Client,
    mut start: wire::AttachStart,
    tty: bool,
) -> Result<u8, Error> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut resize = signal(SignalKind::window_change())?;
    if tty {
        start.terminal = Some(terminal::size());
    }
    let mut terminal = if tty && start.stdin {
        Some(Terminal::enter()?)
    } else {
        None
    };
    let id = start.workspace_id.clone();
    let result = tokio::select! {
        result = attach(&mut client, start, tty, &mut resize) => result,
        _ = interrupt.recv() => Err((error("attachment interrupted"), false)),
        _ = terminate.recv() => Err((error("attachment terminated"), false)),
        _ = hangup.recv() => Err((error("attachment terminated"), false)),
    };
    let restore = terminal.as_mut().map(Terminal::restore).transpose();
    drop(terminal);
    let duplicate = matches!(&result, Err((_, true)));
    if !duplicate {
        let release = result.is_err() || restore.is_err();
        if cleanup(&mut client, &id, release).await.is_err() {
            let reason = match &result {
                Err((err, _)) => err.to_string(),
                Ok(_) if restore.is_err() => "cannot restore terminal mode".to_owned(),
                Ok(_) => "guest exited".to_owned(),
            };
            return Err(io::Error::other(format!(
                "{reason}; workspace cleanup could not be confirmed: {id}"
            ))
            .into());
        }
    }
    restore.map_err(|_| error("cannot restore terminal mode"))?;
    result.map_err(|(err, _)| err)
}

async fn cleanup(client: &mut Client, id: &str, release: bool) -> Result<(), Error> {
    tokio::time::timeout(CLEANUP_TIMEOUT, async {
        let workspace_id = || id.to_owned();
        let mut state = if release {
            client
                .release(wire::ReleaseWorkspaceRequest {
                    workspace_id: workspace_id(),
                })
                .await
                .map_err(|_| error("release failed"))?
                .state
        } else {
            client
                .inspect(wire::GetWorkspaceRequest {
                    workspace_id: workspace_id(),
                })
                .await
                .map_err(|_| error("inspect failed"))?
                .state
        };
        loop {
            if state == wire::WorkspaceState::Released as i32 {
                return Ok(());
            }
            if state == wire::WorkspaceState::CleanupFailed as i32 {
                return Err(error("cleanup failed"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            state = client
                .inspect(wire::GetWorkspaceRequest {
                    workspace_id: workspace_id(),
                })
                .await
                .map_err(|_| error("inspect failed"))?
                .state;
        }
    })
    .await
    .map_err(|_| error("cleanup timed out"))?
}

type AttachResult = Result<u8, (Error, bool)>;

async fn attach(
    client: &mut Client,
    start: wire::AttachStart,
    tty: bool,
    resize: &mut tokio::signal::unix::Signal,
) -> AttachResult {
    let stdin = start.stdin;
    let network = start.network;
    let id = start.workspace_id.clone();
    let (request, request_rx) = mpsc::channel(QUEUE);
    request
        .send(wire::AttachWorkspaceRequest {
            input: Some(wire::attach_workspace_request::Input::Start(start)),
        })
        .await
        .map_err(|_| (error("attachment failed"), false))?;
    let mut stream = tokio::time::timeout(
        ATTACH_TIMEOUT,
        client.attach(ReceiverStream::new(request_rx)),
    )
    .await
    .map_err(|_| (error("host attachment timed out"), false))?
    .map_err(|status| {
        let duplicate = status.code() == tonic::Code::AlreadyExists;
        (
            error(if duplicate {
                "workspace id already used"
            } else {
                "attachment failed"
            }),
            duplicate,
        )
    })?;
    let (input_tx, mut input_rx) = mpsc::channel(QUEUE);
    if stdin {
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            loop {
                let mut buf = vec![0; 8192];
                let next = match input.read(&mut buf) {
                    Ok(0) => Ok(wire::attach_workspace_request::Input::Eof(true)),
                    Ok(n) => {
                        buf.truncate(n);
                        Ok(wire::attach_workspace_request::Input::Stdin(buf))
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => Err(()),
                };
                let done = !matches!(&next, Ok(wire::attach_workspace_request::Input::Stdin(_)));
                if input_tx.blocking_send(next).is_err() || done {
                    break;
                }
            }
        });
    }
    let (stdout, mut stdout_done) = output(false);
    let (stderr, mut stderr_done) = output(true);
    let mut input_open = stdin;
    let mut pending_input = None;
    let mut pending_resize = None;
    let mut pending_output: Option<(bool, Vec<u8>)> = None;
    let mut started = false;
    let exit = loop {
        tokio::select! {
            _ = resize.recv(), if tty => {
                pending_resize = Some(terminal::size());
            }
            item = input_rx.recv(), if input_open && pending_input.is_none() => {
                match item {
                    Some(Ok(input)) => pending_input = Some(input),
                    Some(Err(())) => return Err((error("cannot read standard input"), false)),
                    None => input_open = false,
                }
            }
            _ = &mut stdout_done => return Err((error("cannot write standard output"), false)),
            _ = &mut stderr_done => return Err((error("cannot write standard error"), false)),
            permit = request.reserve(), if pending_resize.is_some() || pending_input.is_some() => {
                let input = if let Some(size) = pending_resize.take() { wire::attach_workspace_request::Input::Resize(size) } else { pending_input.take().unwrap() };
                permit.map_err(|_| (error("attachment input closed"), false))?.send(wire::AttachWorkspaceRequest { input: Some(input) });
            }
            permit = stdout.reserve(), if pending_output.as_ref().is_some_and(|(err, _)| !err) => {
                permit.map_err(|_| (error("cannot write standard output"), false))?.send(pending_output.take().unwrap().1);
            }
            permit = stderr.reserve(), if pending_output.as_ref().is_some_and(|(err, _)| *err) => {
                permit.map_err(|_| (error("cannot write standard error"), false))?.send(pending_output.take().unwrap().1);
            }
            event = stream.message(), if pending_output.is_none() => {
                use wire::attach_workspace_response::Event;
                match event.map_err(|_| (error(if network && !started {
                    "network-enabled workspace failed to start"
                } else {
                    "attachment lost"
                }), false))? {
                    Some(wire::AttachWorkspaceResponse { event: Some(Event::Started(reference)), network_enabled }) if !started && reference.workspace_id == id => {
                        check_network_ack(network, network_enabled).map_err(|err| (err, false))?;
                        started = true;
                    }
                    Some(wire::AttachWorkspaceResponse { event: Some(Event::Stdout(data)), .. }) if started => pending_output = Some((false, data)),
                    Some(wire::AttachWorkspaceResponse { event: Some(Event::Stderr(data)), .. }) if started => pending_output = Some((true, data)),
                    Some(wire::AttachWorkspaceResponse { event: Some(Event::Exit(exit)), .. }) if started => break exit,
                    _ => return Err((error("invalid attachment response"), false)),
                }
            }
        }
    };
    drop(stdout);
    drop(stderr);
    stdout_done
        .await
        .map_err(|_| (error("cannot write standard output"), false))?
        .map_err(|_| (error("cannot write standard output"), false))?;
    stderr_done
        .await
        .map_err(|_| (error("cannot write standard error"), false))?
        .map_err(|_| (error("cannot write standard error"), false))?;
    exit_code(exit).ok_or_else(|| (error("invalid guest exit status"), false))
}

fn check_network_ack(requested: bool, enabled: bool) -> Result<(), Error> {
    if requested && !enabled {
        return Err(error(
            "host did not acknowledge networking; update the host and retry",
        ));
    }
    Ok(())
}

fn exit_code(exit: wire::ExitStatus) -> Option<u8> {
    match exit.outcome {
        Some(wire::exit_status::Outcome::Code(code)) if (0..=255).contains(&code) => {
            Some(code as u8)
        }
        Some(wire::exit_status::Outcome::Signal(signal)) if (1..=127).contains(&signal) => {
            Some((128 + signal) as u8)
        }
        _ => None,
    }
}

fn output(stderr: bool) -> (mpsc::Sender<Vec<u8>>, oneshot::Receiver<io::Result<()>>) {
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(QUEUE);
    let (done, finished) = oneshot::channel();
    std::thread::spawn(move || {
        let result = (|| {
            let mut writer: Box<dyn Write> = if stderr {
                Box::new(io::stderr().lock())
            } else {
                Box::new(io::stdout().lock())
            };
            while let Some(data) = rx.blocking_recv() {
                writer.write_all(&data)?;
                writer.flush()?;
            }
            Ok(())
        })();
        let _ = done.send(result);
    });
    (tx, finished)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networking_requires_host_acknowledgement() {
        assert!(check_network_ack(false, false).is_ok());
        assert!(check_network_ack(true, true).is_ok());
        assert!(
            check_network_ack(true, false)
                .unwrap_err()
                .to_string()
                .contains("update the host")
        );
    }

    #[test]
    fn guest_exit_status_is_preserved() {
        use wire::exit_status::Outcome;
        assert_eq!(
            exit_code(wire::ExitStatus {
                outcome: Some(Outcome::Code(42))
            }),
            Some(42)
        );
        assert_eq!(
            exit_code(wire::ExitStatus {
                outcome: Some(Outcome::Signal(2))
            }),
            Some(130)
        );
        assert_eq!(
            exit_code(wire::ExitStatus {
                outcome: Some(Outcome::Signal(0))
            }),
            None
        );
        assert_eq!(exit_code(wire::ExitStatus { outcome: None }), None);
    }
}
