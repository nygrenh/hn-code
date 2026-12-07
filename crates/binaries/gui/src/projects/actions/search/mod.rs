//! Title search across connected masters.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{IncludeArchived, Intent, MasterPhase, ReadRequest};

use crate::app::App;

use super::super::state::{SEARCH_LIMIT, SearchResults};

/// Longest search query, in bytes.
const MAX_QUERY: usize = 200;

impl App {
    /// Asks every connected master for titles matching the sidebar query.
    pub(super) fn search_masters(&mut self) {
        let query = self.search.trim().to_owned();
        if query.is_empty() || query.len() > MAX_QUERY {
            self.catalog.results = None;
            return;
        }
        self.catalog.results = Some(SearchResults {
            query: query.clone(),
            ..SearchResults::default()
        });
        let ready: Vec<_> = self
            .model
            .masters
            .iter()
            .filter(|m| matches!(m.phase, MasterPhase::Ready))
            .map(|m| m.id)
            .collect();
        for master in ready {
            self.submit(Intent::Read(search_read(master, query.clone())));
        }
    }
}

pub(in crate::projects) fn search_read(master: MasterId, query: String) -> ReadRequest {
    ReadRequest::SearchSessions {
        master,
        query,
        project: None,
        include_archived: IncludeArchived::Yes,
        limit: SEARCH_LIMIT,
    }
}
