//! The runtime as an iced subscription: snapshots and events become messages.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::{ClientSnapshot, LocalStoreOperation, RuntimeEvent};
use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream};

use crate::app::{Cause, Message};

use super::Live;
use super::prepare::Preparer;
use super::snapshot;

/// Messages buffered towards the UI; the runtime never waits on it because
/// snapshots coalesce and events have their own bounded stream.
const BUFFER: usize = 64;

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
        RuntimeEvent::WrongMasterKey { master } => {
            Some(Message::RuntimeNotice(Cause::WrongMaster, Some(master)))
        }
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
            Some(Message::RuntimeNotice(Cause::Store(operation), master))
        }
        RuntimeEvent::TaskFailed { task } => {
            tracing::warn!(task, "runtime task failed");
            Some(Message::RuntimeNotice(Cause::TaskStopped, None))
        }
        _ => None,
    }
}

/// Snapshot changes and runtime events of `live`, until the runtime stops.
///
/// Starts with the current snapshot. Cancelled when the subscription is
/// dropped; that only stops reading, the runtime keeps running.
pub(crate) fn feed(live: &Live) -> impl Stream<Item = Message> + use<> {
    let mut handle = live.handle().clone();
    let mut events = live.take_first_events();
    iced::stream::channel(BUFFER, async move |mut out: mpsc::Sender<Message>| {
        let mut preparer = Preparer::default();
        let first = snapshot_message(&mut preparer, handle.snapshot());
        if out.send(first).await.is_err() {
            return;
        }
        loop {
            let message = tokio::select! {
                changed = handle.changed() => match changed {
                    Ok(snapshot) => snapshot_message(&mut preparer, snapshot),
                    Err(_stopped) => Message::RuntimeStopped,
                },
                event = events.next() => match event {
                    Some(event) => match event_message(&mut preparer, event, handle.snapshot()) {
                        Some(message) => message,
                        None => continue,
                    },
                    None => Message::RuntimeStopped,
                },
            };
            let stopped = matches!(message, Message::RuntimeStopped);
            if out.send(message).await.is_err() || stopped {
                return;
            }
        }
    })
}
