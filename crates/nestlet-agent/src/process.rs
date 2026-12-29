use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::task::{Context, Poll};

use nestlet_protocol::v3::{self, process_event::Event};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_stream::{Stream, wrappers::ReceiverStream};
use tonic::Status;

pub(crate) const MAX_PROCESSES: usize = 32;
pub(crate) const QUEUE: usize = 16;

type Registration = (
    u64,
    OwnedSemaphorePermit,
    mpsc::Receiver<oneshot::Sender<bool>>,
);

pub(crate) struct Processes {
    pub(crate) next: AtomicU64,
    pub(crate) running: Mutex<HashMap<u64, mpsc::Sender<oneshot::Sender<bool>>>>,
    pub(crate) streams: Arc<Semaphore>,
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) spawn_gate: Mutex<Option<(oneshot::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    /// Replaces the interval of the periodic check.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) tick: Option<std::time::Duration>,
    /// Behaves like a kernel without pidfds.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) without_pidfd: bool,
}

impl Default for Processes {
    fn default() -> Self {
        Self {
            next: AtomicU64::default(),
            running: Mutex::default(),
            streams: Arc::new(Semaphore::new(MAX_PROCESSES)),
            #[cfg(all(test, target_os = "linux"))]
            spawn_gate: Mutex::default(),
            #[cfg(all(test, target_os = "linux"))]
            tick: None,
            #[cfg(all(test, target_os = "linux"))]
            without_pidfd: false,
        }
    }
}

impl Processes {
    pub(crate) fn register(&self) -> Result<Registration, Box<Status>> {
        let permit = Arc::clone(&self.streams)
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("process stream limit reached"))?;
        let (stops, requests) = mpsc::channel(QUEUE);
        let mut running = self
            .running
            .lock()
            .map_err(|_| Status::internal("process registry unavailable"))?;
        if running.len() >= MAX_PROCESSES {
            return Err(Status::resource_exhausted("process limit reached").into());
        }
        let id = self
            .next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| Status::resource_exhausted("process IDs exhausted"))?
            + 1;
        running.insert(id, stops);
        Ok((id, permit, requests))
    }

    pub(crate) async fn stop(&self, id: u64) -> Result<v3::StopResponse, Box<Status>> {
        let sender = self
            .running
            .lock()
            .map_err(|_| Status::internal("process registry unavailable"))?
            .get(&id)
            .cloned()
            .ok_or_else(|| Status::not_found("execution not found"))?;
        let (reply, result) = oneshot::channel();
        sender
            .try_send(reply)
            .map_err(|_| Status::resource_exhausted("stop queue full or execution ended"))?;
        let confirmed = result
            .await
            .map_err(|_| Status::unavailable("termination outcome uncertain"))?;
        if !confirmed {
            return Err(Status::unavailable("termination outcome uncertain").into());
        }
        Ok(v3::StopResponse { confirmed })
    }
}

#[derive(Debug)]
pub(crate) struct ProcessStream {
    pub(crate) events: ReceiverStream<Result<v3::ProcessEvent, Status>>,
    pub(crate) permit: Option<OwnedSemaphorePermit>,
}

impl Stream for ProcessStream {
    type Item = Result<v3::ProcessEvent, Status>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let result = Pin::new(&mut self.events).poll_next(cx);
        if matches!(
            &result,
            Poll::Ready(
                None | Some(Err(_))
                    | Some(Ok(v3::ProcessEvent {
                        event: Some(Event::Exited(_) | Event::OutputFailure(_))
                    }))
            )
        ) {
            self.permit.take();
        }
        result
    }
}

#[cfg(test)]
impl ProcessStream {
    pub(crate) async fn recv(&mut self) -> Option<Result<v3::ProcessEvent, Status>> {
        tokio_stream::StreamExt::next(self).await
    }
}

pub(crate) fn event(event: Event) -> v3::ProcessEvent {
    v3::ProcessEvent { event: Some(event) }
}
