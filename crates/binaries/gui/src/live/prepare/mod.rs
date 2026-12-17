//! Parses transcripts off the UI thread, before a model reaches it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use client_state::re_exports::SessionId;
use client_state::view::Q;

use crate::conversation::prepared::PreparedSession;
use crate::model::Model;

/// Remembers the last preparation, so only changed turns are parsed again.
#[derive(Debug, Default)]
pub(crate) struct Preparer {
    last: HashMap<Q<SessionId>, Arc<PreparedSession>>,
}

impl Preparer {
    /// The preparation of every transcript of `model`, for [`Model::prepared`].
    pub(crate) fn prepare(&mut self, model: &Model) -> HashMap<Q<SessionId>, Arc<PreparedSession>> {
        self.last = model
            .transcripts
            .iter()
            .map(|(id, view)| {
                let previous = self.last.get(id).map(Arc::as_ref);
                (*id, Arc::new(PreparedSession::new(view, previous)))
            })
            .collect();
        self.last.clone()
    }
}
