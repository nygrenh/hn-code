//! Message recovery independent of the bounded pending-action views.
use crate::prelude::*;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use id_base::SessionId;

use crate::view::{IntentFailure, IntentId, IntentStatus, RpcFailure};

/// Why submitted text is available for recovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftFailure {
    /// This send failed.
    Failed(IntentFailure),
    /// Delivery is unknown. The same change may still be retried by the outbox.
    Uncertain,
    /// A concurrent change needs to be resolved before delivery.
    Conflict(RpcFailure),
}

/// One submitted message retained for recovery.
#[derive(Clone, Eq, PartialEq)]
pub struct FailedDraft {
    /// The send whose text was retained.
    pub intent: IntentId,
    /// Submitted message text.
    pub text: Arc<str>,
    /// Why the message is unconfirmed.
    pub failure: DraftFailure,
}

impl fmt::Debug for FailedDraft {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FailedDraft")
            .field("intent", &self.intent)
            .field("text_bytes", &self.text.len())
            .field("failure", &self.failure)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
enum Text {
    Submitted(Arc<str>),
    Recoverable(FailedDraft),
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(super) struct Drafts {
    by_session: BTreeMap<Q<SessionId>, BTreeMap<IntentId, Text>>,
    by_intent: BTreeMap<IntentId, Q<SessionId>>,
}

impl fmt::Debug for Drafts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Drafts")
            .field("count", &self.by_intent.len())
            .finish()
    }
}

impl Drafts {
    pub(super) fn all_failed(&self) -> impl Iterator<Item = (Q<SessionId>, &FailedDraft)> {
        self.by_session.iter().flat_map(|(session, drafts)| {
            drafts.values().filter_map(move |text| match text {
                Text::Recoverable(draft) => Some((*session, draft)),
                Text::Submitted(_) => None,
            })
        })
    }

    pub(super) fn failed(&self, session: Q<SessionId>) -> impl Iterator<Item = &FailedDraft> {
        self.by_session
            .get(&session)
            .into_iter()
            .flat_map(BTreeMap::values)
            .filter_map(|text| match text {
                Text::Recoverable(draft) => Some(draft),
                Text::Submitted(_) => None,
            })
    }

    pub(super) fn begin(&mut self, id: IntentId, session: Q<SessionId>, markdown: &str) {
        self.by_intent.insert(id, session);
        self.by_session
            .entry(session)
            .or_default()
            .insert(id, Text::Submitted(Arc::from(markdown)));
    }

    pub(super) fn discard(&mut self, session: Q<SessionId>, id: IntentId) {
        if matches!(
            self.by_session
                .get(&session)
                .and_then(|texts| texts.get(&id)),
            Some(Text::Recoverable(_))
        ) {
            self.remove(session, id);
        }
    }

    fn remove(&mut self, session: Q<SessionId>, id: IntentId) {
        if self.by_intent.get(&id) != Some(&session) {
            return;
        }
        self.by_intent.remove(&id);
        if let Some(texts) = self.by_session.get_mut(&session) {
            texts.remove(&id);
            if texts.is_empty() {
                self.by_session.remove(&session);
            }
        }
    }

    pub(super) fn apply(&mut self, id: IntentId, status: &IntentStatus) {
        let Some(session) = self.by_intent.get(&id).copied() else {
            return;
        };
        let failure = match status {
            IntentStatus::Queued => return,
            IntentStatus::Uncertain => DraftFailure::Uncertain,
            IntentStatus::Conflict(failure) => DraftFailure::Conflict(failure.clone()),
            IntentStatus::Failed(failure) => DraftFailure::Failed(failure.clone()),
            IntentStatus::Completed(_) => {
                self.remove(session, id);
                return;
            }
        };
        if let Some(text) = self
            .by_session
            .get_mut(&session)
            .and_then(|drafts| drafts.get_mut(&id))
        {
            let retained = match text {
                Text::Submitted(retained)
                | Text::Recoverable(FailedDraft { text: retained, .. }) => Arc::clone(retained),
            };
            *text = Text::Recoverable(FailedDraft {
                intent: id,
                text: retained,
                failure,
            });
        }
    }
}
