//! Catalogue reads: sent when typing pauses or more are asked for, answered
//! through the catalog's tracked intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::view::{
    CatalogRefresh, Intent, IntentFailure, IntentId, ModelPageView, ReadRequest,
};

use crate::app::{App, Layer, LayerId};

use super::Picker;

/// A catalogue read in flight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Asked {
    /// Its number; only the latest read's answer is applied.
    pub(crate) id: IntentId,
    /// Whether it continues the listed pages.
    pub(crate) more: bool,
}

impl App {
    /// Sends a catalogue read for the form's model text. Only OpenRouter
    /// offers a catalogue; other kinds clear the list.
    pub(in crate::profiles) fn models_request(
        &mut self,
        picker: Picker,
        refresh: CatalogRefresh,
        more: bool,
    ) {
        let Some(form) = self.layers.profiles_mut() else {
            return;
        };
        let pending = form.search(picker);
        if more && (pending.next.is_none() || pending.loading()) {
            return;
        }
        form.search_mut(picker).due = None;
        if !form.is_openrouter() || form.submitting() {
            return;
        }
        let (Some(kind), Some(master)) = (form.kind, form.target(&self.model)) else {
            return;
        };
        let query = form
            .search(picker)
            .query(kind, form.query_text(picker), refresh, more);
        let read = Intent::Read(ReadRequest::ListModels(master, query));
        let sent = self.submit_id(read);
        if let Some(form) = self.layers.profiles_mut() {
            let search = form.search_mut(picker);
            search.asked = sent.map(|id| Asked { id, more });
            if sent.is_none() {
                search.failed = Some(IntentFailure::NotConnected);
            }
        }
    }

    /// Sends the waiting first-page read once its time came.
    pub(crate) fn models_tick(&mut self, now: Instant) {
        for picker in Picker::ALL {
            let due = self
                .layers
                .profiles()
                .and_then(|form| form.search(picker).due);
            if due.is_some_and(|due| due <= now) {
                self.models_request(picker, CatalogRefresh::Cached, false);
            }
        }
    }

    /// Lists an answered page of the latest read.
    pub(in crate::profiles) fn models_reply(
        &mut self,
        owner: LayerId,
        picker: Picker,
        id: IntentId,
        page: &ModelPageView,
    ) {
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return;
        };
        let search = form.search_mut(picker);
        if let Some(asked) = search.asked.filter(|a| a.id == id) {
            search.asked = None;
            search.apply(asked.more, page);
        }
    }

    /// Shows why the latest read failed; the list stays.
    pub(in crate::profiles) fn models_failed(
        &mut self,
        owner: LayerId,
        picker: Picker,
        id: IntentId,
        failure: &IntentFailure,
    ) {
        let Some(Layer::Profiles(form)) = self.layers.layer_mut(owner) else {
            return;
        };
        let search = form.search_mut(picker);
        if search.asked.is_some_and(|a| a.id == id) {
            search.asked = None;
            search.failed = Some(failure.clone());
        }
    }
}
