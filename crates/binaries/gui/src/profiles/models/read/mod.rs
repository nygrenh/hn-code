//! Catalogue reads: sent when typing pauses or more are asked for, answered
//! through the catalog's tracked intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::view::{CatalogRefresh, Intent, IntentFailure, ModelPageView, ReadRequest};

use crate::app::App;
use crate::projects::Tracked;

/// A catalogue read in flight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Asked {
    /// Its number; only the latest read's answer is applied.
    pub(crate) seq: u64,
    /// Whether it continues the listed pages.
    pub(crate) more: bool,
}

impl App {
    /// Sends a catalogue read for the form's model text. Only OpenRouter
    /// offers a catalogue; other kinds clear the list.
    pub(crate) fn models_request(&mut self, refresh: CatalogRefresh, more: bool) {
        let Some(form) = &mut self.profiles else {
            return;
        };
        form.search.due = None;
        let (Some(kind), Some(master)) = (form.kind, form.target(&self.model)) else {
            return;
        };
        if !form.is_openrouter() || (more && form.search.next.is_none()) {
            form.search.models.clear();
            form.search.next = None;
            return;
        }
        let query = form.search.query(kind, form.search_text(), refresh, more);
        let seq = form.search.sent.wrapping_add(1);
        form.search.sent = seq;
        let read = Intent::Read(ReadRequest::ListModels(master, query));
        let sent = self.catalog_submit(read, Tracked::Models(master, seq));
        if let Some(form) = &mut self.profiles {
            form.search.asked = sent.then_some(Asked { seq, more });
            if !sent {
                form.search.failed = Some("hn-code is not connected to the master".into());
            }
        }
    }

    /// Sends the waiting first-page read once its time came.
    pub(crate) fn models_tick(&mut self, now: Instant) {
        let due = self.profiles.as_ref().and_then(|f| f.search.due);
        if due.is_some_and(|due| due <= now) {
            self.models_request(CatalogRefresh::Cached, false);
        }
    }

    /// Lists an answered page of the latest read.
    pub(crate) fn models_reply(&mut self, seq: u64, page: &ModelPageView) {
        let Some(search) = self.profiles.as_mut().map(|f| &mut f.search) else {
            return;
        };
        if let Some(asked) = search.asked.filter(|a| a.seq == seq) {
            search.asked = None;
            search.apply(asked.more, page);
        }
    }

    /// Shows why the latest read failed; the list stays.
    pub(crate) fn models_failed(&mut self, seq: u64, failure: &IntentFailure) {
        let Some(search) = self.profiles.as_mut().map(|f| &mut f.search) else {
            return;
        };
        if search.asked.is_some_and(|a| a.seq == seq) {
            search.asked = None;
            search.failed = Some(crate::errors::human_failure(failure));
        }
    }
}
