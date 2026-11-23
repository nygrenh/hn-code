//! A runtime snapshot as the shell's [`Model`].
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::ClientSnapshot;

use crate::model::{MasterPart, Model};

/// Merges every master of `snapshot`; transcripts are shared, not copied.
pub(crate) fn model(snapshot: &ClientSnapshot) -> Model {
    let parts = snapshot
        .masters()
        .filter_map(|id| snapshot.master(id))
        .map(|master| MasterPart {
            label: master.record().map(|record| record.label.clone()),
            connection: master.connection().clone(),
            list: Arc::clone(master.session_list()),
            attention: Arc::clone(master.attention()),
        })
        .collect();
    let mut model = Model::merge(parts, |session| snapshot.session(session).cloned());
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
    model
}
