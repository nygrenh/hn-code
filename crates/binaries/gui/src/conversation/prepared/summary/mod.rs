//! Summary markers and texts made ahead of the view.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use client_present::SummaryMarker;
use client_state::re_exports::TurnId;
use client_state::view::{
    ContentView, ContextChoice, ContextPlace, ContextRootView, ContextSeed, SessionView,
    SummaryMark, TurnView,
};
use id_base::{ContextRootId, SummaryId};

use crate::ui::{Doc, parse_markdown};

/// The text of a summary and what stands beside it. A root never changes.
#[derive(Debug)]
pub(crate) struct PreparedRoot {
    /// `None` when the text has to be read first, or is that of a plan.
    pub(crate) doc: Option<Doc>,
    pub(crate) author: Option<String>,
    pub(crate) kept: Vec<String>,
    pub(super) unusual: HashSet<char>,
}

impl PreparedRoot {
    fn new(view: &SessionView, root: &ContextRootView) -> Self {
        let text = match &root.seed {
            ContextSeed::Summary {
                text: ContentView::Inline(text),
                ..
            } => Some(text),
            ContextSeed::Summary { .. } | ContextSeed::Plan => None,
        };
        let kept = client_present::kept_word_for_word(view, root);
        let shown = kept.iter().chain(text).flat_map(|text| text.chars());
        Self {
            unusual: shown.filter(|c| !c.is_ascii()).collect(),
            doc: text.map(|text| parse_markdown(text)),
            author: client_present::summary_author(view, root),
            kept,
        }
    }
}

/// What a marker is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MarkId {
    Run(SummaryId),
    Root(ContextRootId),
}

/// One marker of a turn.
#[derive(Debug)]
pub(crate) struct PreparedMark {
    pub(crate) id: MarkId,
    pub(crate) marker: SummaryMarker,
    place: ContextPlace,
    /// A plan's marker follows the line that starts the work on it.
    opening: bool,
}

/// Where among the rows of a turn a marker stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Spot {
    /// Before everything the turn holds.
    Opening,
    /// Before its entry with this index, or at its end.
    Entry(usize),
    /// Below the turn.
    After,
}

impl PreparedMark {
    pub(crate) fn spot(&self, turn: &TurnView) -> Spot {
        match self.place.index_in(turn) {
            _ if self.opening => Spot::Opening,
            Some(index) => Spot::Entry(index),
            None => Spot::After,
        }
    }
}

/// The summaries of one session.
#[derive(Debug, Default)]
pub(crate) struct PreparedSummaries {
    marks: HashMap<TurnId, Vec<PreparedMark>>,
    roots: HashMap<ContextRootId, Arc<PreparedRoot>>,
    /// What an undo and a redo choose now.
    pub(crate) undo: Option<ContextChoice>,
    pub(crate) redo: Option<ContextChoice>,
    /// The root the next message starts from.
    pub(crate) current: Option<ContextRootId>,
    /// What the whole session cost, for the end of the newest turn.
    pub(crate) cost: Option<String>,
}

impl PreparedSummaries {
    pub(super) fn new(view: &SessionView, previous: Option<&Self>) -> Self {
        let mut marks: HashMap<_, Vec<_>> = HashMap::new();
        for (place, mark) in view.summaries.marks() {
            let (id, marker) = match mark {
                SummaryMark::Run(run) => {
                    (MarkId::Run(run.id), client_present::run_marker(view, run))
                }
                SummaryMark::Root(root) => (
                    MarkId::Root(root.id),
                    client_present::root_marker(view, root),
                ),
            };
            let plan = matches!(mark, SummaryMark::Root(root) if root.seed == ContextSeed::Plan);
            marks.entry(place.turn).or_default().push(PreparedMark {
                id,
                marker,
                place,
                opening: plan,
            });
        }
        let roots = view.summaries.roots.iter().map(|root| {
            let kept = previous.and_then(|previous| previous.roots.get(&root.id));
            let prepared = || Arc::new(PreparedRoot::new(view, root));
            (root.id, kept.map_or_else(prepared, Arc::clone))
        });
        let leaf = view.active_leaf.and_then(|leaf| view.turn(leaf));
        Self {
            marks,
            roots: roots.collect(),
            undo: view.undo_root(),
            redo: view.redo_root(),
            current: view.current_root().map(|root| root.id),
            cost: leaf.and_then(|leaf| client_present::session_cost(view, leaf)),
        }
    }

    /// The markers of `turn`, oldest first at each place.
    pub(crate) fn marks(&self, turn: TurnId) -> &[PreparedMark] {
        self.marks.get(&turn).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn root(&self, root: ContextRootId) -> Option<&PreparedRoot> {
        self.roots.get(&root).map(Arc::as_ref)
    }

    /// Non-ASCII characters of the texts that `previous` does not have.
    pub(super) fn new_characters<'a>(
        &'a self,
        previous: Option<&'a Self>,
    ) -> impl Iterator<Item = char> + 'a {
        let known = move |id| previous.is_some_and(|previous| previous.roots.contains_key(id));
        let fresh = self.roots.iter().filter(move |(id, _)| !known(id));
        fresh.flat_map(|(_, root)| root.unusual.iter().copied())
    }
}
