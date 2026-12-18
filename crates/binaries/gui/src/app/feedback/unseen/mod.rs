//! Sessions that finished a turn while the user was elsewhere; cleared once seen.
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::SessionId;
use client_state::view::Q;

use super::viewer::{Place, Viewer};

/// Sessions with news the user has not looked at.
#[derive(Debug, Default)]
pub(crate) struct Unseen {
    sessions: HashSet<Q<SessionId>>,
}

impl Unseen {
    /// Marks `session` unless the user sees it right now.
    pub(super) fn mark(&mut self, session: Q<SessionId>, viewer: &Viewer) {
        if !viewer.sees(Place::Conversation(session)) {
            self.sessions.insert(session);
        }
    }

    /// Drops sessions the user now sees or that no longer exist.
    pub(super) fn settle(&mut self, viewer: &Viewer, exists: impl Fn(Q<SessionId>) -> bool) {
        self.sessions
            .retain(|session| exists(*session) && !viewer.sees(Place::Conversation(*session)));
    }

    pub(crate) fn contains(&self, session: Q<SessionId>) -> bool {
        self.sessions.contains(&session)
    }
}

#[cfg(test)]
mod tests;
