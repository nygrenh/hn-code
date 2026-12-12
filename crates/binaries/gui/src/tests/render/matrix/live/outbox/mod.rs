//! Capture one offline send and make it available to the next runtime.
use crate::prelude::*;

use std::sync::{Arc, Mutex, PoisonError};

use client_state::re_exports::{IdempotencyKey, MasterId, Timestamp};
use client_state::view::{OutboxState, SendPreview};
use client_state::{Error, OutboxStore, OwnerInstance, StoredIntent};

use crate::app::App;
use crate::tests::live::delivery::offline_sends_with_outbox;

#[derive(Debug, Default)]
struct FixtureOutbox {
    captured: Mutex<Option<StoredIntent>>,
    claimable: Mutex<Option<StoredIntent>>,
}

impl OutboxStore for FixtureOutbox {
    fn put_intent(
        &self,
        _: OwnerInstance,
        intent: &StoredIntent,
        _: Timestamp,
    ) -> Result<(), Error> {
        self.captured
            .lock()
            .map_err(poisoned)?
            .get_or_insert_with(|| intent.clone());
        Ok(())
    }

    fn remove_intent(&self, _: OwnerInstance, _: MasterId, _: IdempotencyKey) -> Result<(), Error> {
        Ok(())
    }

    fn heartbeat(&self, _: OwnerInstance, _: Timestamp) -> Result<(), Error> {
        Ok(())
    }

    fn claim_intents(
        &self,
        _: OwnerInstance,
        master: MasterId,
        _: Timestamp,
    ) -> Result<Vec<StoredIntent>, Error> {
        let mut entry = self.claimable.lock().map_err(poisoned)?;
        Ok(entry
            .take_if(|entry| entry.master == master)
            .into_iter()
            .collect())
    }
}

fn poisoned<T>(error: PoisonError<T>) -> Error {
    Error::port(
        "render fixture outbox",
        std::io::Error::other(error.to_string()),
    )
}

pub(in crate::tests::render::matrix) async fn offline() -> App {
    let store = Arc::new(FixtureOutbox::default());
    drop(offline_sends_with_outbox(Some(store.clone())).await);
    let restored = store
        .captured
        .lock()
        .expect("fixture capture lock")
        .take()
        .expect("first runtime persisted an offline send");
    assert_eq!(restored.state, OutboxState::Pending);
    assert_eq!(restored.attempts, 0);
    *store.claimable.lock().expect("fixture claim lock") = Some(restored);
    let app = offline_sends_with_outbox(Some(store)).await;
    let session = app.active.expect("fixture session");
    let rows = app
        .model
        .snapshot
        .master(session.master())
        .expect("master")
        .outbox();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter()
            .filter(|row| row.send_preview == Some(SendPreview::StatusOnly))
            .count(),
        1
    );
    app
}
