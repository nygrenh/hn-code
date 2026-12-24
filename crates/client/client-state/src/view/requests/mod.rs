//! Request facts retained independently of the event stream.
use crate::prelude::*;

use std::sync::Arc;

use id_base::{MasterId, SessionId};

use super::{Intent, IntentId, IntentStatus, Mutation, ReadRequest};

pub use drafts::{DraftFailure, FailedDraft};
pub use pending::{ActionOutcome, IntentAction, MAX_PENDING, PendingState, PendingView};
pub use remote::{Fetch, Remote, RemoteSource};
pub use target::Target;

mod drafts;
mod pending;
mod remote;
mod target;

/// A snapshot of resource reads, pending changes and unconfirmed message text.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RequestViews {
    reads: remote::Reads,
    script_pages: remote::Reads,
    pending: pending::Pending,
    drafts: drafts::Drafts,
}

impl RequestViews {
    /// Latest data and fetch state for a resource query.
    /// Catalogue refresh policy does not change the identity of its results.
    ///
    /// Blob chunks are streamed in reply events. Their readers own assembly.
    pub fn remote(&self, query: &ReadRequest) -> Remote<Arc<super::IntentReply>> {
        if matches!(
            query,
            ReadRequest::ReadChildren { .. } | ReadRequest::ReadScripts { .. }
        ) {
            self.script_pages.get(query)
        } else {
            self.reads.get(query)
        }
    }

    /// The newest still-pending action on this target, if tracked.
    /// The oldest view is evicted at [`MAX_PENDING`]; delivery and text recovery continue.
    pub fn pending_for(&self, target: Target) -> Option<&PendingView> {
        self.pending.get(target)
    }

    /// The newest completed action for this target, until its next submission.
    pub fn outcome_for(&self, target: Target) -> Option<&ActionOutcome> {
        self.pending.outcome(target)
    }

    /// Unconfirmed messages to recover, in ascending intent-id order.
    ///
    /// The client retains this user-owned text in memory until its send is
    /// confirmed or the caller discards the copy. Evicting a pending action
    /// never evicts its text. Embedders own any persistence across runs.
    pub fn failed_drafts(&self, session: Q<SessionId>) -> impl Iterator<Item = &FailedDraft> {
        self.drafts.failed(session)
    }

    /// All unconfirmed submitted text, paired with its master-qualified session
    /// key. Ordering is by session key and then intent id.
    pub fn all_failed_drafts(&self) -> impl Iterator<Item = (Q<SessionId>, &FailedDraft)> {
        self.drafts.all_failed()
    }

    pub(crate) fn begin(&mut self, id: IntentId, intent: &Intent) {
        match intent {
            Intent::Read(read)
                if matches!(
                    read,
                    ReadRequest::ReadChildren { .. } | ReadRequest::ReadScripts { .. }
                ) =>
            {
                self.script_pages.begin(id, read, remote::MAX_SCRIPT_PAGES);
            }
            Intent::Read(read) => self.reads.begin(id, read, remote::MAX_READS),
            Intent::OpenSession { session, .. } | Intent::CloseSession(session) => {
                self.script_pages.forget_session(*session);
            }
            Intent::Mutate(mutation) | Intent::MutateKeyed { mutation, .. } => {
                self.begin_mutation(id, mutation);
            }
            Intent::Connect(_)
            | Intent::Disconnect(_)
            | Intent::Pair { .. }
            | Intent::SubscribeAttention(_)
            | Intent::UnsubscribeAttention(_)
            | Intent::OpenQueue { .. }
            | Intent::CloseQueue(_)
            | Intent::DiscardFailedDraft { .. }
            | Intent::ResolveConflict { .. }
            | Intent::SetSessionDefaults { .. }
            | Intent::SetModelServer { .. }
            | Intent::ChangeEnvironment { .. }
            | Intent::ProbeLocalModels { .. } => {}
        }
    }

    pub(crate) fn begin_mutation(&mut self, id: IntentId, mutation: &Mutation) {
        self.pending.begin(id, mutation);
        if let Mutation::SendTurn {
            session, markdown, ..
        } = mutation
        {
            self.drafts.begin(id, *session, markdown);
        }
    }

    pub(crate) fn discard_draft(&mut self, session: Q<SessionId>, id: IntentId) {
        self.drafts.discard(session, id);
    }

    pub(crate) fn action(&self, id: IntentId) -> Option<IntentAction> {
        self.pending.action(id)
    }

    pub(crate) fn apply(&mut self, id: IntentId, status: &IntentStatus) {
        self.reads.apply(id, status);
        self.script_pages.apply(id, status);
        self.pending.apply(id, status);
        self.drafts.apply(id, status);
    }

    pub(crate) fn disconnected(&mut self, master: MasterId) {
        self.reads.disconnected(master);
        self.script_pages.disconnected(master);
    }

    pub(crate) fn forget_reads(&mut self, master: MasterId) {
        self.reads.forget(master);
        self.script_pages.forget(master);
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<RequestViews>();
    assert_send_sync::<Remote<Arc<super::IntentReply>>>();
    assert_send_sync::<PendingView>();
    assert_send_sync::<ActionOutcome>();
    assert_send_sync::<FailedDraft>();
};
