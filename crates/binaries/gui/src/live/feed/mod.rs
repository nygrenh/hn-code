//! The runtime as an iced subscription: snapshots and events become messages.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::{ClientSnapshot, LocalStoreOperation, RuntimeEvent};
use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream};

use crate::app::Message;

use super::Live;
use super::snapshot;

/// Messages buffered towards the UI; the runtime never waits on it because
/// snapshots coalesce and events have their own bounded stream.
const BUFFER: usize = 64;

/// Converts a published snapshot off the UI thread.
fn snapshot_message(snapshot: &ClientSnapshot) -> Message {
    Message::Snapshot(Arc::new(snapshot::model(snapshot)))
}

/// What the UI is told about a runtime event, if anything.
fn event_message(event: RuntimeEvent, latest: &ClientSnapshot) -> Option<Message> {
    match event {
        RuntimeEvent::CredentialSaved { master } => Some(Message::Connection(
            crate::connection::ConnMsg::CredentialSaved(master),
        )),
        RuntimeEvent::Client(event) => Some(Message::Client(event)),
        // Events were dropped for this reader: the snapshot is authoritative.
        RuntimeEvent::Resync { .. } => Some(snapshot_message(latest)),
        RuntimeEvent::WrongMasterKey { master } => Some(Message::RuntimeNotice(format!(
            "master {master} answered with a different key; not connecting to it"
        ))),
        RuntimeEvent::LocalStoreFailed {
            master: Some(master),
            operation: LocalStoreOperation::SaveCredential | LocalStoreOperation::SaveEntry,
            message,
        } => Some(Message::Connection(
            crate::connection::ConnMsg::CredentialSaveFailed(master, message),
        )),
        RuntimeEvent::LocalStoreFailed {
            operation, message, ..
        } => {
            let what = match operation {
                LocalStoreOperation::SaveCredential => "device key",
                LocalStoreOperation::SaveEntry => "master registry",
                _ => "local store",
            };
            Some(Message::RuntimeNotice(format!(
                "{what} could not be saved: {message}"
            )))
        }
        RuntimeEvent::TaskFailed { task } => {
            Some(Message::RuntimeNotice(format!("client task {task} failed")))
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
        if out
            .send(snapshot_message(&handle.snapshot()))
            .await
            .is_err()
        {
            return;
        }
        loop {
            let message = tokio::select! {
                changed = handle.changed() => match changed {
                    Ok(snapshot) => snapshot_message(&snapshot),
                    Err(_stopped) => Message::RuntimeStopped,
                },
                event = events.next() => match event {
                    Some(event) => match event_message(event, &handle.snapshot()) {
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
