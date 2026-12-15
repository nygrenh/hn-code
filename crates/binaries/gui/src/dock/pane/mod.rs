//! The fixed set of dock panes and a total map keyed by them.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::ops::{Index, IndexMut};

/// Number of panes; the tree always holds all of them.
pub(crate) const PANE_COUNT: usize = 6;

/// A dock pane. Editor and Terminal are placeholders until design gate G6.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum Pane {
    /// The transcript and composer.
    Conversation,
    /// Per-session work queue.
    Queue,
    /// Diffs of the session's changes.
    Changes,
    /// Notifications across masters.
    Activity,
    /// File editor (gate G6).
    Editor,
    /// Terminal (gate G6).
    Terminal,
}

impl Pane {
    /// Every pane, in persisted index order.
    pub(crate) const ALL: [Self; PANE_COUNT] = [
        Self::Conversation,
        Self::Queue,
        Self::Changes,
        Self::Activity,
        Self::Editor,
        Self::Terminal,
    ];

    /// Explains why an unfinished pane has no working content yet.
    pub(crate) const fn coming_soon(self) -> Option<&'static str> {
        match self {
            Self::Changes => Some("Coming soon: changes from tool runs will appear here."),
            Self::Editor => Some("Coming soon: edit project files here."),
            Self::Terminal => Some("Coming soon: run project commands here."),
            Self::Conversation | Self::Queue | Self::Activity => None,
        }
    }

    /// Whether the pane has working content and is offered to the user.
    pub(crate) const fn is_built(self) -> bool {
        self.coming_soon().is_none()
    }

    /// Stable index used by the saved layout file.
    pub(crate) const fn index(self) -> usize {
        self as usize
    }

    /// The pane with a persisted index.
    pub(crate) fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// Display title.
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Conversation => "Conversation",
            Self::Queue => "Queue",
            Self::Changes => "Changes",
            Self::Activity => "Activity",
            Self::Editor => "Editor",
            Self::Terminal => "Terminal",
        }
    }
}

/// One value per pane.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Panes<T>([T; PANE_COUNT]);

impl<T> Panes<T> {
    /// A map built from `f`.
    pub(crate) fn from_fn(mut f: impl FnMut(Pane) -> T) -> Self {
        Self(Pane::ALL.map(&mut f))
    }

    /// Pairs of pane and value, in [`Pane::ALL`] order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (Pane, &T)> {
        Pane::ALL.into_iter().zip(self.0.iter())
    }

    /// The values, in [`Pane::ALL`] order.
    pub(crate) fn into_values(self) -> [T; PANE_COUNT] {
        self.0
    }

    /// The map with `f` applied to every value.
    pub(crate) fn map<U>(self, f: impl FnMut(T) -> U) -> Panes<U> {
        Panes(self.0.map(f))
    }
}

impl Panes<bool> {
    /// Panes whose flag is set.
    pub(crate) fn set(&self) -> impl Iterator<Item = Pane> + '_ {
        self.iter().filter(|(_, on)| **on).map(|(pane, _)| pane)
    }

    /// How many flags are set.
    pub(crate) fn count(&self) -> usize {
        self.set().count()
    }
}

impl<T> Index<Pane> for Panes<T> {
    type Output = T;

    fn index(&self, pane: Pane) -> &T {
        let [a, b, c, d, e, f] = &self.0;
        match pane {
            Pane::Conversation => a,
            Pane::Queue => b,
            Pane::Changes => c,
            Pane::Activity => d,
            Pane::Editor => e,
            Pane::Terminal => f,
        }
    }
}

impl<T> IndexMut<Pane> for Panes<T> {
    fn index_mut(&mut self, pane: Pane) -> &mut T {
        let [a, b, c, d, e, f] = &mut self.0;
        match pane {
            Pane::Conversation => a,
            Pane::Queue => b,
            Pane::Changes => c,
            Pane::Activity => d,
            Pane::Editor => e,
            Pane::Terminal => f,
        }
    }
}

impl<T> From<[T; PANE_COUNT]> for Panes<T> {
    fn from(values: [T; PANE_COUNT]) -> Self {
        Self(values)
    }
}
