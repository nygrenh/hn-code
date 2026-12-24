//! Summaries of the conversation: asking for one, its marker, undo and redo.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use client_state::re_exports::{ItemId, SessionId};
use client_state::view::{
    BlobText, ContextChoice, IntentId, ItemKind, MutationKind, Q, SessionView, Target,
};
use id_base::ContextRootId;

use crate::model::Model;
use crate::ui::Doc;

pub(crate) use ask::{left_out, summarise_button};
pub(crate) use row::{SummaryCx, marks};

mod ask;
mod row;
mod update;

/// One context root of one session.
pub(crate) type Key = (Q<SessionId>, ContextRootId);

/// Marker events and requests for a summary.
#[derive(Clone, Debug)]
pub(crate) enum SummaryMsg {
    /// Asks for a summary of the open session, with this focus.
    Ask(Option<String>),
    /// Chooses what the next message starts from.
    Select(Q<SessionId>, ContextChoice),
    /// A text was parsed.
    Ready(Key, Option<Arc<Doc>>),
}

/// How far reading a long text is.
#[derive(Debug)]
enum Text {
    Reading {
        intent: IntentId,
        reader: Box<BlobText>,
    },
    /// Read and verified; being parsed.
    Parsing,
    Ready(Arc<Doc>),
    Failed,
}

/// Summaries asked for here, and the long texts of open markers.
#[derive(Debug, Default)]
pub(crate) struct SummariesUi {
    /// Requests on their way.
    asked: HashMap<IntentId, Q<SessionId>>,
    /// Queued requests, whose refusal only the queue tells.
    queued: HashSet<(Q<SessionId>, ItemId)>,
    texts: HashMap<Key, Text>,
}

/// Whether a request of `kind` is on its way or waits in the queue.
pub(crate) fn waits(model: &Model, session: Q<SessionId>, kind: ItemKind) -> bool {
    let sent = match kind {
        ItemKind::Summarise => MutationKind::Summarise,
        _ => MutationKind::SelectContextRoot,
    };
    let target = Target::Session(session);
    let pending = model.pending_for(target).is_some_and(|it| it.kind == sent);
    let queue = model.queue(session);
    pending
        || queue.is_some_and(|queue| {
            let mut items = queue.items();
            items.any(|item| item.kind == kind && !item.state.is_over())
        })
}

/// Whether a summary is written or asked for.
pub(crate) fn busy(model: &Model, view: &SessionView) -> bool {
    view.summaries.running().is_some() || waits(model, view.session, ItemKind::Summarise)
}
