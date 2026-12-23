use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Streaming;

use super::{
    client::Client,
    terminal::{self, Terminal},
};
use crate::host_grpc::machines::wire;

const QUEUE: usize = 4;
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);
const ATTACH_TIMEOUT: Duration = Duration::from_secs(15);
type Error = Box<dyn std::error::Error>;

fn error(message: &'static str) -> Error {
    io::Error::other(message).into()
}

/// What `nestlet run` asks of the host: one machine from a catalog image reference (pulled by the
/// host when missing), one process in it. An empty `argv` is the image's default command. Unless
/// `remove`, the machine is detached: nothing owns it and the CLI never deletes it.
pub(super) enum Source {
    Image(String),
    Snapshot(String),
}

pub(super) struct Start {
    pub(super) request_id: String,
    pub(super) name: String,
    pub(super) remove: bool,
    pub(super) source: Source,
    pub(super) argv: Vec<String>,
    pub(super) env: HashMap<String, String>,
    pub(super) stdin: bool,
    pub(super) network: bool,
    pub(super) mounts: Vec<wire::Mount>,
}

/// The machine of a run, as far as it got: with `--rm` it is destroyed at the end, and it lives
/// as long as the owner stream is held.
#[derive(Default)]
struct Session {
    id: Option<String>,
    owner: Option<Streaming<wire::Machine>>,
}

/// Runs `work` with the terminal in raw mode (when interactive on a tty) until it ends or the CLI
/// is interrupted, terminated or hung up; the work is then dropped, which cancels its streams.
/// Returns its result and the outcome of restoring the terminal.
async fn attached<F, Fut>(
    tty: bool,
    stdin: bool,
    work: F,
) -> Result<(Result<u8, Error>, io::Result<()>), Error>
where
    F: FnOnce(Option<wire::TerminalSize>, tokio::signal::unix::Signal) -> Fut,
    Fut: Future<Output = Result<u8, Error>>,
{
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let resize = signal(SignalKind::window_change())?;
    let size = tty.then(terminal::size);
    let mut terminal = if tty && stdin {
        Some(Terminal::enter()?)
    } else {
        None
    };
    let result = tokio::select! {
        result = work(size, resize) => result,
        _ = interrupt.recv() => Err(error("attachment interrupted")),
        _ = terminate.recv() => Err(error("attachment terminated")),
        _ = hangup.recv() => Err(error("attachment terminated")),
    };
    let restore = terminal
        .as_mut()
        .map(Terminal::restore)
        .transpose()
        .map(drop);
    Ok((result, restore))
}

pub(super) async fn run(mut client: Client, start: Start, tty: bool) -> Result<u8, Error> {
    let mut session = Session::default();
    let (stdin, remove) = (start.stdin, start.remove);
    let (client_ref, session_ref) = (&mut client, &mut session);
    let (result, restore) = attached(tty, stdin, move |size, mut resize| async move {
        execute(client_ref, start, size, session_ref, &mut resize).await
    })
    .await?;
    if let Some(id) = session.id.take() {
        if !remove {
            eprintln!(
                "machine {id} keeps running: nestlet exec -it {id} /bin/sh to enter, nestlet rm -f {id} to remove"
            );
        } else if cleanup(&mut client, id.clone()).await.is_err() {
            let reason = match &result {
                Err(err) => err.to_string(),
                Ok(_) if restore.is_err() => "cannot restore terminal mode".to_owned(),
                Ok(_) => "guest exited".to_owned(),
            };
            return Err(io::Error::other(format!(
                "{reason}; machine cleanup could not be confirmed: {id}"
            ))
            .into());
        }
    }
    drop(session.owner);
    restore.map_err(|_| error("cannot restore terminal mode"))?;
    result
}

/// Runs `argv` in a machine that already exists; the machine is never stopped or deleted.
pub(super) async fn exec(
    mut client: Client,
    machine_id: String,
    argv: Vec<String>,
    env: HashMap<String, String>,
    stdin: bool,
    tty: bool,
) -> Result<u8, Error> {
    let client = &mut client;
    let (result, restore) = attached(tty, stdin, move |terminal, mut resize| async move {
        process(
            client,
            process_start(machine_id, argv, env, stdin, terminal),
            &mut resize,
        )
        .await
    })
    .await?;
    restore.map_err(|_| error("cannot restore terminal mode"))?;
    result
}

fn process_start(
    machine_id: String,
    argv: Vec<String>,
    env: HashMap<String, String>,
    stdin: bool,
    terminal: Option<wire::TerminalSize>,
) -> wire::ProcessStart {
    wire::ProcessStart {
        machine_id,
        image_default: argv.is_empty(),
        argv,
        env: env
            .into_iter()
            .map(|(key, value)| wire::ProcessEnv { key, value })
            .collect(),
        stdin,
        terminal,
        ..Default::default()
    }
}

/// Destroying is synchronous and idempotent: the reply says whether the machine is gone.
pub(super) async fn cleanup(client: &mut Client, id: String) -> Result<(), Error> {
    tokio::time::timeout(CLEANUP_TIMEOUT, async {
        let machine = client
            .delete(id)
            .await
            .map_err(|_| error("release failed"))?;
        match wire::MachineState::try_from(machine.state) {
            Ok(wire::MachineState::Destroyed) => Ok(()),
            Ok(wire::MachineState::CleanupFailed) => Err(error("cleanup failed")),
            _ => Err(error("cleanup incomplete")),
        }
    })
    .await
    .map_err(|_| error("cleanup timed out"))?
}

async fn execute(
    client: &mut Client,
    start: Start,
    terminal: Option<wire::TerminalSize>,
    session: &mut Session,
    resize: &mut tokio::signal::unix::Signal,
) -> Result<u8, Error> {
    let Start {
        request_id,
        name,
        remove,
        source,
        argv,
        env,
        stdin,
        network,
        mounts,
    } = start;
    let (image, snapshot) = match source {
        Source::Image(reference) => (
            Some(wire::ImageRef {
                host_id: String::new(),
                reference,
            }),
            String::new(),
        ),
        Source::Snapshot(name) => (None, name),
    };
    let machine = client
        .create(wire::CreateMachineRequest {
            request_id,
            image,
            snapshot,
            name,
            mounts: mounts.clone(),
            nat: network.then_some(wire::NatNetwork {}),
            ownership_mode: if remove {
                wire::OwnershipMode::Stream
            } else {
                wire::OwnershipMode::Detached
            } as i32,
            ..Default::default()
        })
        .await
        .map_err(|status| {
            if !mounts.is_empty() {
                // A refused mount names its volume or path; the host's message says which.
                return Error::from(format!("machine failed to start: {}", status.message()));
            }
            start_failure(&status, network)
        })?;
    let id = machine.machine_id;
    session.id = Some(id.clone());
    if remove {
        session.owner = Some(
            tokio::time::timeout(ATTACH_TIMEOUT, client.own(id.clone()))
                .await
                .map_err(|_| error("host attachment timed out"))?
                .map_err(|_| error("attachment failed"))?,
        );
    }
    process(
        client,
        process_start(id, argv, env, stdin, terminal),
        resize,
    )
    .await
}

async fn process(
    client: &mut Client,
    start: wire::ProcessStart,
    resize: &mut tokio::signal::unix::Signal,
) -> Result<u8, Error> {
    use wire::run_machine_process_request::Message as Input;
    use wire::run_machine_process_response::Message as Event;
    let stdin = start.stdin;
    let tty = start.terminal.is_some();
    let (request, request_rx) = mpsc::channel(QUEUE);
    request
        .send(wire::RunMachineProcessRequest {
            message: Some(Input::Start(start)),
        })
        .await
        .map_err(|_| error("attachment failed"))?;
    let mut stream = tokio::time::timeout(
        ATTACH_TIMEOUT,
        client.run_process(ReceiverStream::new(request_rx)),
    )
    .await
    .map_err(|_| error("host attachment timed out"))?
    .map_err(|status| match status.code() {
        // The host owns validation: its reason (e.g. an image with no default command) is the message.
        tonic::Code::InvalidArgument | tonic::Code::FailedPrecondition => {
            io::Error::other(status.message().to_owned()).into()
        }
        _ => error("attachment failed"),
    })?;
    let (input_tx, mut input_rx) = mpsc::channel(QUEUE);
    if stdin {
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            loop {
                let mut buf = vec![0; 8192];
                let next = match input.read(&mut buf) {
                    Ok(0) => Ok(Input::Eof(true)),
                    Ok(n) => {
                        buf.truncate(n);
                        Ok(Input::Stdin(buf))
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => Err(()),
                };
                let done = !matches!(&next, Ok(Input::Stdin(_)));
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
                    Some(Err(())) => return Err(error("cannot read standard input")),
                    None => input_open = false,
                }
            }
            _ = &mut stdout_done => return Err(error("cannot write standard output")),
            _ = &mut stderr_done => return Err(error("cannot write standard error")),
            permit = request.reserve(), if pending_resize.is_some() || pending_input.is_some() => {
                let input = if let Some(size) = pending_resize.take() { Input::Resize(size) } else { pending_input.take().unwrap() };
                permit.map_err(|_| error("attachment input closed"))?.send(wire::RunMachineProcessRequest { message: Some(input) });
            }
            permit = stdout.reserve(), if pending_output.as_ref().is_some_and(|(err, _)| !err) => {
                permit.map_err(|_| error("cannot write standard output"))?.send(pending_output.take().unwrap().1);
            }
            permit = stderr.reserve(), if pending_output.as_ref().is_some_and(|(err, _)| *err) => {
                permit.map_err(|_| error("cannot write standard error"))?.send(pending_output.take().unwrap().1);
            }
            event = stream.message(), if pending_output.is_none() => {
                match event.map_err(|_| error("attachment lost"))? {
                    Some(wire::RunMachineProcessResponse { message: Some(Event::Started(true)) }) if !started => started = true,
                    Some(wire::RunMachineProcessResponse { message: Some(Event::Stdout(data)) }) if started => pending_output = Some((false, data)),
                    Some(wire::RunMachineProcessResponse { message: Some(Event::Stderr(data)) }) if started => pending_output = Some((true, data)),
                    Some(wire::RunMachineProcessResponse { message: Some(Event::Exit(exit)) }) if started => break exit,
                    _ => return Err(error("invalid attachment response")),
                }
            }
        }
    };
    drop(stdout);
    drop(stderr);
    stdout_done
        .await
        .map_err(|_| error("cannot write standard output"))?
        .map_err(|_| error("cannot write standard output"))?;
    stderr_done
        .await
        .map_err(|_| error("cannot write standard error"))?
        .map_err(|_| error("cannot write standard error"))?;
    exit_code(exit).ok_or_else(|| error("invalid guest exit status"))
}

/// The host owns validation, so its reason for refusing a machine (NAT forbidden, passt missing,
/// a refused image) is the message; anything else stays generic.
fn start_failure(status: &tonic::Status, network: bool) -> Error {
    match status.code() {
        tonic::Code::InvalidArgument
        | tonic::Code::FailedPrecondition
        | tonic::Code::NotFound
        | tonic::Code::PermissionDenied => io::Error::other(status.message().to_owned()).into(),
        _ if network => error("network-enabled machine failed to start"),
        _ => error("machine failed to start"),
    }
}

fn exit_code(exit: wire::ProcessExit) -> Option<u8> {
    match exit.outcome {
        Some(wire::process_exit::Outcome::Code(code)) if (0..=255).contains(&code) => {
            Some(code as u8)
        }
        Some(wire::process_exit::Outcome::Signal(signal)) if (1..=127).contains(&signal) => {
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
    fn a_refused_start_shows_the_host_reason() {
        let passt =
            "nat network needs passt, which this host does not have: install the passt package";
        let refused = tonic::Status::failed_precondition(passt);
        assert_eq!(start_failure(&refused, true).to_string(), passt);
        let image = tonic::Status::permission_denied("the image does not exist");
        assert_eq!(
            start_failure(&image, false).to_string(),
            "the image does not exist"
        );
        let lost = tonic::Status::unavailable("connection reset");
        assert_eq!(
            start_failure(&lost, true).to_string(),
            "network-enabled machine failed to start"
        );
        assert_eq!(
            start_failure(&lost, false).to_string(),
            "machine failed to start"
        );
    }

    #[test]
    fn guest_exit_status_is_preserved() {
        use wire::process_exit::Outcome;
        assert_eq!(
            exit_code(wire::ProcessExit {
                outcome: Some(Outcome::Code(42))
            }),
            Some(42)
        );
        assert_eq!(
            exit_code(wire::ProcessExit {
                outcome: Some(Outcome::Signal(2))
            }),
            Some(130)
        );
        assert_eq!(
            exit_code(wire::ProcessExit {
                outcome: Some(Outcome::Signal(0))
            }),
            None
        );
        assert_eq!(exit_code(wire::ProcessExit { outcome: None }), None);
    }
}
