//! The provider's model catalogue: a search that follows the model field once
//! typing pauses, paged from the master's cache.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::view::{
    CatalogFreshness, CatalogRefresh, IntentFailure, ModelPageView, ModelParam, ModelView,
    ModelsQuery, PageCursor, PageReset, ProviderKind,
};

pub(crate) use read::Asked;

mod read;

/// How long typing must pause before the catalogue is searched.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(300);
/// Clock tick while a read waits on typing to pause.
pub(crate) const TICK: Duration = Duration::from_millis(100);
/// Models asked per page.
pub(crate) const PAGE: u16 = 20;
/// Longest search text the master takes, in bytes.
const MAX_QUERY: usize = 64;

/// The two independent model pickers in an edit form.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Picker {
    Primary,
    Fallback,
}

impl Picker {
    pub(super) const ALL: [Self; 2] = [Self::Primary, Self::Fallback];
}

impl super::ProfileForm {
    pub(super) fn query_text(&self, picker: Picker) -> &str {
        match picker {
            Picker::Primary => &self.query,
            Picker::Fallback => &self.fallback_query,
        }
    }

    pub(super) fn search(&self, picker: Picker) -> &ModelSearch {
        match picker {
            Picker::Primary => &self.search,
            Picker::Fallback => &self.fallback_search,
        }
    }

    pub(super) fn search_mut(&mut self, picker: Picker) -> &mut ModelSearch {
        match picker {
            Picker::Primary => &mut self.search,
            Picker::Fallback => &mut self.fallback_search,
        }
    }
}

/// Catalogue search state of the form.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ModelSearch {
    /// When the next first-page read goes out; `None` when none waits.
    pub(crate) due: Option<Instant>,
    /// The read in flight; older answers are dropped.
    pub(crate) asked: Option<Asked>,
    /// Lists models without tool support too.
    pub(crate) all_models: bool,
    /// Models in upstream order.
    pub(crate) models: Vec<ModelView>,
    /// Continuation of the listed pages.
    pub(crate) next: Option<PageCursor>,
    /// Matching models over all pages.
    pub(crate) total: u32,
    /// Whether the master's last refresh failed.
    pub(crate) stale: bool,
    /// Why the last read failed.
    pub(crate) failed: Option<client_state::view::IntentFailure>,
}

impl ModelSearch {
    /// Schedules a first-page read `DEBOUNCE` after `now`.
    pub(crate) fn schedule(&mut self, now: Instant) {
        self.due = Some(now + DEBOUNCE);
    }

    /// Whether a read is waiting to go out or in flight.
    pub(crate) fn loading(&self) -> bool {
        self.due.is_some() || self.asked.is_some()
    }

    /// The first-page query for `text`, or the next page of the listed one.
    pub(crate) fn query(
        &self,
        kind: ProviderKind,
        text: &str,
        refresh: CatalogRefresh,
        more: bool,
    ) -> ModelsQuery {
        let text = text.trim();
        let text = (!text.is_empty() && text.len() <= MAX_QUERY).then(|| text.to_owned());
        ModelsQuery {
            provider: kind,
            text,
            require: if self.all_models {
                Vec::new()
            } else {
                vec![ModelParam::Tools]
            },
            refresh,
            after: if more { self.next.clone() } else { None },
            limit: PAGE,
        }
    }

    /// Applies an answered page; `more` says it continued the listed pages.
    pub(crate) fn apply(&mut self, more: bool, page: &ModelPageView) {
        if !more || page.reset == PageReset::Reset {
            self.models.clear();
        }
        self.models.extend(page.models.iter().cloned());
        self.next.clone_from(&page.next);
        self.total = page.total;
        self.stale = page.freshness == CatalogFreshness::Stale;
        self.failed = None;
    }

    /// The listed model `id`.
    pub(crate) fn model(&self, id: &str) -> Option<&ModelView> {
        self.models.iter().find(|m| m.id == id)
    }
}
