use super::*;
use nestlet_protocol::v3 as guest;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const QUEUE: usize = 4;

impl Service {
    pub(super) async fn attach_stream(
        &self,
        mut input: tonic::Streaming<wire::AttachWorkspaceRequest>,
    ) -> Result<Response<ReceiverStream<Result<wire::AttachWorkspaceResponse, Status>>>, Box<Status>>
    {
        let first = tokio::time::timeout(HEADER_TIMEOUT, input.message())
            .await
            .map_err(|_| Status::deadline_exceeded("attachment header timed out"))?
            .map_err(|_| Status::invalid_argument("invalid attachment header"))?
            .ok_or_else(|| Status::invalid_argument("missing attachment header"))?;
        let Some(wire::attach_workspace_request::Input::Start(start)) = first.input else {
            return Err(Status::invalid_argument("missing attachment header").into());
        };
        validate_workload(
            &start.workspace_id,
            &start.image_id,
            &start.argv,
            &start.env,
        )
        .map_err(Status::invalid_argument)?;
        if start.terminal.as_ref().is_some_and(|s| !valid_size(s)) {
            return Err(Status::invalid_argument("invalid terminal size").into());
        }
        let layout = self
            .inner
            .images
            .get(&start.image_id)
            .ok_or_else(|| Status::invalid_argument("unknown image"))?
            .clone();
        let id = start.workspace_id.clone();
        {
            let mut records = self.inner.records.lock().unwrap();
            if records.contains_key(&id) {
                return Err(Status::already_exists("workspace id already used").into());
            }
            if records.len() >= self.inner.max_records
                || records
                    .values()
                    .filter(|r| r.request.is_some() && r.state != wire::WorkspaceState::Released)
                    .count()
                    >= self.inner.max_active
            {
                return Err(Status::resource_exhausted("workspace capacity exhausted").into());
            }
            records.insert(
                id.clone(),
                Record {
                    request: Some(Reservation::Attached {
                        image_id: start.image_id.clone(),
                    }),
                    state: wire::WorkspaceState::Starting,
                    deadline: Some(Instant::now() + self.inner.ttl),
                    endpoint: None,
                    exit: None,
                    failure: None,
                    cleanup_failed: false,
                    worker: true,
                    cleaning: false,
                    cleanup: None,
                },
            );
        }
        let (output, receiver) = mpsc::channel(QUEUE);
        let service = self.clone();
        tokio::spawn(async move {
            service
                .run_attachment(id, layout, start, input, output)
                .await;
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }

    async fn run_attachment(
        &self,
        id: String,
        layout: PathBuf,
        start: wire::AttachStart,
        mut input: tonic::Streaming<wire::AttachWorkspaceRequest>,
        output: mpsc::Sender<Result<wire::AttachWorkspaceResponse, Status>>,
    ) {
        let (tx, rx) = mpsc::channel(QUEUE);
        let tty = start.terminal.is_some();
        let network = start.network;
        let workspace_proxy = start
            .env
            .keys()
            .any(|key| crate::process::is_proxy_env(key));
        let terminal = start.terminal.map(|s| guest::TerminalSize {
            rows: s.rows,
            cols: s.cols,
        });
        let first = guest::RunInput {
            input: Some(guest::run_input::Input::Start(guest::RunStart {
                process: Some(guest::StartRequest {
                    root: guest::ProcessRoot::Workspace as i32,
                    argv: start.argv,
                    cwd: None,
                    env: start
                        .env
                        .into_iter()
                        .map(|(key, value)| guest::Env { key, value })
                        .collect(),
                    user: None,
                    ignore_output: false,
                    proxy_env: Vec::new(),
                }),
                stdin: start.stdin,
                terminal,
                guest_statistics: self.inner.foreground_guest_statistics,
            })),
        };
        let _ = tx.send(first).await;
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel();
        let input_task = tokio::spawn(async move {
            let mut eof = false;
            let result = loop {
                let item = match input.message().await {
                    Ok(Some(item)) => item,
                    Ok(None) => break None,
                    Err(_) => break Some(Status::invalid_argument("attachment input lost")),
                };
                let next = match item.input {
                    Some(wire::attach_workspace_request::Input::Stdin(data))
                        if !eof && start.stdin =>
                    {
                        for chunk in data.chunks(8192) {
                            if tx
                                .send(guest::RunInput {
                                    input: Some(guest::run_input::Input::Stdin(chunk.to_vec())),
                                })
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        continue;
                    }
                    Some(wire::attach_workspace_request::Input::Eof(true))
                        if !eof && start.stdin =>
                    {
                        eof = true;
                        guest::run_input::Input::Eof(true)
                    }
                    Some(wire::attach_workspace_request::Input::Resize(size))
                        if tty && valid_size(&size) =>
                    {
                        guest::run_input::Input::Resize(guest::TerminalSize {
                            rows: size.rows,
                            cols: size.cols,
                        })
                    }
                    _ => break Some(Status::invalid_argument("invalid attachment input")),
                };
                if tx
                    .send(guest::RunInput { input: Some(next) })
                    .await
                    .is_err()
                {
                    break None;
                }
            };
            let _ = done_tx.send(result);
        });
        let control = Control {
            inner: self.inner.clone(),
            id: id.clone(),
        };
        let driver = self.inner.driver.clone();
        let c = control.clone();
        let mut prepared = tokio::task::spawn_blocking(move || driver.attach(&layout, &c, network));
        let mut tick = tokio::time::interval((self.inner.ttl / 4).min(Duration::from_millis(100)));
        let mut cancelled = false;
        let prepared = loop {
            tokio::select! {
                result = &mut prepared => break result,
                _ = output.closed(), if !cancelled => {
                    let mut records = self.inner.records.lock().unwrap();
                    records.get_mut(&id).unwrap().deadline = None;
                    cancelled = true;
                }
                result = &mut done_rx, if !cancelled => {
                    if let Ok(Some(status)) = result { let _ = output.try_send(Err(status)); }
                    let mut records = self.inner.records.lock().unwrap();
                    records.get_mut(&id).unwrap().deadline = None;
                    cancelled = true;
                }
                _ = tick.tick(), if !cancelled => if !self.keep_attached(&id) { cancelled = true; },
            }
        };
        if cancelled {
            input_task.abort();
        }
        let (session, resource) = match prepared {
            Ok(Ok(value)) => value,
            Ok(Err(completion)) => {
                input_task.abort();
                let message = match completion.failure {
                    Some(wire::FailureKind::Preparation) => "workspace preparation failed",
                    _ if network => "network-enabled workspace startup failed",
                    _ => "workspace startup failed",
                };
                self.finish_attachment(&id, completion);
                let _ = output.try_send(Err(Status::unavailable(message)));
                return;
            }
            Err(_) => {
                input_task.abort();
                self.finish_attachment(
                    &id,
                    Completion {
                        failure: Some(wire::FailureKind::WorkspaceStart),
                        exit: None,
                        cleanup: None,
                    },
                );
                let _ = output.try_send(Err(Status::unavailable("workspace start failed")));
                return;
            }
        };
        if cancelled {
            self.finish_attachment(
                &id,
                Completion {
                    failure: None,
                    exit: None,
                    cleanup: Some(resource),
                },
            );
            return;
        }
        let mut run = Box::pin(crate::foreground::run(
            &session,
            rx,
            self.inner.foreground_guest_statistics,
            workspace_proxy,
        ));
        let mut stream = loop {
            tokio::select! {
                _ = output.closed() => { input_task.abort(); self.finish_attachment(&id, Completion { failure: None, exit: None, cleanup: Some(resource) }); return; }
                result = &mut done_rx => { if let Ok(Some(status)) = result { let _ = output.try_send(Err(status)); } input_task.abort(); self.finish_attachment(&id, Completion { failure: None, exit: None, cleanup: Some(resource) }); return; }
                _ = tick.tick() => if !self.keep_attached(&id) { input_task.abort(); self.finish_attachment(&id, Completion { failure: None, exit: None, cleanup: Some(resource) }); return; },
                result = &mut run => match result {
                    Ok(stream) => break stream,
                    Err(status) => { input_task.abort(); self.finish_attachment(&id, Completion { failure: Some(wire::FailureKind::WorkloadStart), exit: None, cleanup: Some(resource) }); let _ = output.try_send(Err(*status)); return; }
                }
            }
        };
        let mut started = false;
        let mut pending = None;
        let mut completion = Completion {
            failure: None,
            exit: None,
            cleanup: Some(resource),
        };
        loop {
            tokio::select! {
                _ = output.closed() => break,
                _ = tick.tick() => if !self.keep_attached(&id) { break; },
                result = &mut done_rx => { if let Ok(Some(status)) = result { let _ = output.try_send(Err(status)); } break; },
                permit = output.reserve(), if pending.is_some() => {
                    match permit { Ok(permit) => { permit.send(Ok(pending.take().unwrap())); }, Err(_) => break }
                },
                event = stream.message(), if pending.is_none() => {
                    let event = match event { Ok(Some(event)) => event.event, _ => { completion.failure = Some(if started { wire::FailureKind::ObservationLost } else { wire::FailureKind::WorkloadStart }); let _ = output.try_send(Err(Status::unavailable("workload observation lost"))); break; } };
                    let event = match event {
                        Some(guest::process_event::Event::Started(_)) if !started => {
                            started = true;
                            let mut records = self.inner.records.lock().unwrap();
                            let record = records.get_mut(&id).unwrap();
                            if record.deadline.is_none() { break; }
                            record.state = wire::WorkspaceState::Running;
                            wire::attach_workspace_response::Event::Started(wire::WorkspaceRef { workspace_id: id.clone() })
                        }
                        Some(guest::process_event::Event::Stdout(data)) if started => wire::attach_workspace_response::Event::Stdout(data),
                        Some(guest::process_event::Event::Stderr(data)) if started => wire::attach_workspace_response::Event::Stderr(data),
                        Some(guest::process_event::Event::Exited(exit)) if started => {
                            let outcome = match exit.outcome {
                                Some(guest::exited::Outcome::Code(code)) => wire::exit_status::Outcome::Code(code),
                                Some(guest::exited::Outcome::Signal(signal)) => wire::exit_status::Outcome::Signal(signal),
                                None => { completion.failure = Some(wire::FailureKind::ObservationLost); break; }
                            };
                            let exit = wire::ExitStatus { outcome: Some(outcome) };
                            completion.exit = Some(exit);
                            completion.failure = Some(wire::FailureKind::WorkloadExit);
                            break;
                        }
                        _ => { completion.failure = Some(wire::FailureKind::ObservationLost); let _ = output.try_send(Err(Status::unavailable("workload observation lost"))); break; }
                    };
                    let network_enabled = network && matches!(event, wire::attach_workspace_response::Event::Started(_));
                    pending = Some(wire::AttachWorkspaceResponse { event: Some(event), network_enabled });
                }
            }
        }
        input_task.abort();
        let exit = completion.exit;
        self.finish_attachment(&id, completion);
        if let Some(exit) = exit {
            let _ = output
                .send(Ok(wire::AttachWorkspaceResponse {
                    event: Some(wire::attach_workspace_response::Event::Exit(exit)),
                    network_enabled: false,
                }))
                .await;
        }
    }

    fn keep_attached(&self, id: &str) -> bool {
        let mut records = self.inner.records.lock().unwrap();
        let record = records.get_mut(id).unwrap();
        expire_record(record, Instant::now());
        if record.deadline.is_none() {
            return false;
        }
        record.deadline = Some(Instant::now() + self.inner.ttl);
        true
    }

    fn finish_attachment(&self, id: &str, completion: Completion) {
        let mut records = self.inner.records.lock().unwrap();
        let record = records.get_mut(id).unwrap();
        expire_record(record, Instant::now());
        record.worker = false;
        record.deadline = None;
        record.endpoint = None;
        if let Some(failure) = completion.failure {
            record.failure.get_or_insert(failure);
        }
        record.exit = completion.exit;
        record.cleanup = completion.cleanup;
        record.state = wire::WorkspaceState::Releasing;
        self.cleanup(id, record);
    }
}

fn valid_size(size: &wire::TerminalSize) -> bool {
    (1..=65535).contains(&size.rows) && (1..=65535).contains(&size.cols)
}
