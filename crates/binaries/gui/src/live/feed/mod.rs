//! The runtime as an iced subscription: snapshots and events become messages.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::{
    ClientHandle, ClientSnapshot, EventStream, LocalStoreOperation, RuntimeEvent,
};
use client_state::view::ClientEvent;
use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream};

use crate::app::feedback::{AppTrouble, MasterTrouble};
use crate::app::{Event, Message};

use super::Live;
use super::pace::{Events, Pacer, Published, Step};
use super::prepare::Preparer;
use super::snapshot;

/// Messages buffered towards the UI; the runtime never waits on it because
/// snapshots coalesce and events have their own bounded stream.
const BUFFER: usize = 64;

impl Published for ClientHandle {
    type State = Arc<ClientSnapshot>;

    async fn changed(&mut self) -> bool {
        Self::changed(self).await.is_ok()
    }

    fn latest(&self) -> (u64, Self::State) {
        let snapshot = self.snapshot();
        (snapshot.version(), snapshot)
    }
}

impl Events for EventStream {
    type Event = RuntimeEvent;

    async fn next(&mut self) -> Option<RuntimeEvent> {
        Self::next(self).await
    }
}

/// Whether `event` only announces a change the snapshot carries, so the UI gets no message.
pub(super) fn only_announces(event: &RuntimeEvent) -> bool {
    matches!(
        event,
        RuntimeEvent::Client(
            ClientEvent::Session { .. }
                | ClientEvent::SessionListChanged { .. }
                | ClientEvent::Attention { .. }
                | ClientEvent::QueueChanged { .. }
        )
    )
}

/// Converts a published snapshot and parses its transcripts off the UI thread.
fn snapshot_message(preparer: &mut Preparer, snapshot: Arc<ClientSnapshot>) -> Message {
    let mut model = snapshot::model(snapshot);
    model.prepared = preparer.prepare(&model);
    Message::Snapshot(Arc::new(model))
}

/// What the UI is told about a runtime event, if anything.
fn event_message(
    preparer: &mut Preparer,
    event: RuntimeEvent,
    latest: Arc<ClientSnapshot>,
) -> Option<Message> {
    match event {
        RuntimeEvent::CredentialSaved { master } => Some(Message::Connection(
            crate::connection::ConnMsg::CredentialSaved(master),
        )),
        RuntimeEvent::Client(event) => Some(Message::Client(event)),
        // Events were dropped for this reader: the snapshot is authoritative.
        RuntimeEvent::Resync { .. } => Some(snapshot_message(preparer, latest)),
        RuntimeEvent::WrongMasterKey { master } => Some(Message::Report(Event::Master(
            master,
            MasterTrouble::Identity,
        ))),
        RuntimeEvent::LocalStoreFailed {
            master: Some(master),
            operation: LocalStoreOperation::SaveCredential | LocalStoreOperation::SaveEntry,
            message,
        } => {
            tracing::warn!(%master, %message, "connection credential was not stored");
            Some(Message::Connection(
                crate::connection::ConnMsg::CredentialSaveFailed(master),
            ))
        }
        RuntimeEvent::LocalStoreFailed {
            master,
            operation,
            message,
        } => {
            tracing::warn!(?operation, %message, "local store operation failed");
            Some(Message::Report(Event::Store(master, operation)))
        }
        RuntimeEvent::TaskFailed { task } => {
            tracing::warn!(task, "runtime task failed");
            Some(Message::Report(Event::App(AppTrouble::Task)))
        }
        _ => None,
    }
}

/// Snapshot changes and runtime events of `live`, until the runtime stops.
///
/// Starts with the current snapshot, then sends the latest at most once per
/// [`SNAPSHOT_INTERVAL`](super::pace::SNAPSHOT_INTERVAL), or ahead of an event the UI
/// acts on. Those keep their order; [`only_announces`] ones are skipped. Cancelled when the subscription is
/// dropped; that only stops reading, the runtime keeps running.
pub(crate) fn feed(live: &Live) -> impl Stream<Item = Message> + use<> {
    let handle = live.handle().clone();
    let events = live.take_first_events();
    iced::stream::channel(BUFFER, async move |out: mpsc::Sender<Message>| {
        let latest = handle.clone();
        let pacer = Pacer::new(handle, events, only_announces);
        forward(pacer, move || latest.snapshot(), out).await;
    })
}

/// Sends what `pacer` yields as messages until the runtime or the reader stops.
async fn forward<P, E>(
    mut pacer: Pacer<P, E>,
    latest: impl Fn() -> Arc<ClientSnapshot>,
    mut out: mpsc::Sender<Message>,
) where
    P: Published<State = Arc<ClientSnapshot>>,
    E: Events<Event = RuntimeEvent>,
{
    let mut preparer = Preparer::default();
    loop {
        let mut missed = false;
        let message = match pacer.next().await {
            Step::State(snapshot) => snapshot_message(&mut preparer, snapshot),
            Step::Event(event) => {
                missed = matches!(event, RuntimeEvent::Resync { .. });
                match event_message(&mut preparer, event, latest()) {
                    Some(message) => message,
                    None => continue,
                }
            }
            Step::Stopped => Message::RuntimeStopped,
        };
        let stopped = matches!(message, Message::RuntimeStopped);
        if out.send(message).await.is_err() || stopped {
            return;
        }
        // The snapshot has no replies to reads, so whoever waits for one has to know.
        if missed && out.send(Message::EventsMissed).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
