//! A runtime snapshot as the shell's [`Model`].
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::ClientSnapshot;
use client_state::view::OutboxPersistence;

use crate::model::Model;

/// Merges every master of `snapshot`; transcripts are shared, not copied.
pub(crate) fn model(snapshot: Arc<ClientSnapshot>) -> Model {
    let mut model = Model::from_merged(snapshot.merged_masters(), |session| {
        snapshot.session(session).cloned()
    });
    model.queues = model
        .list
        .sessions
        .iter()
        .filter_map(|row| {
            snapshot
                .queue(row.id)
                .map(|view| (row.id, Arc::clone(view)))
        })
        .collect();
    model.unsaved = snapshot
        .masters()
        .filter_map(|id| snapshot.master(id))
        .flat_map(|master| master.outbox())
        .filter(|row| row.persistence == OutboxPersistence::MemoryOnly)
        .map(|row| row.intent)
        .collect();
    model.snapshot = snapshot;
    model
}
