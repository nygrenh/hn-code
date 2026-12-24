//! `/summarise`, `/summary`, and notices about summaries that change.
use crate::prelude::*;

use std::collections::HashSet;

use client_present::{SummariseText, summary_refusal};
use client_state::re_exports::{ItemId, TurnId};
use client_state::view::{
    BlobText, BlobTextStep, ContentView, ContextChoice, Intent, IntentId, IntentReply,
    IntentStatus, ItemKind, Mutation, QueueView, SessionStatus, SessionView, SyncState,
};
use id_base::ContextRootId;

use super::super::render::RenderMsg;
use super::Ui;
use crate::output;

/// Said when the text of a summary does not arrive.
const UNREADABLE: &str = "The summary could not be read. Type /summary to try again.";

/// What the UI remembers about summaries between two paints.
#[derive(Debug, Default)]
pub(in crate::tui) struct Summaries {
    /// Queued summaries, undos and redos of this UI; a refusal is only told by the queue.
    asked: HashSet<ItemId>,
    /// The text that is read to be printed.
    reading: Option<Reading>,
    seen: Option<Seen>,
}

#[derive(Debug)]
struct Reading {
    intent: IntentId,
    root: ContextRootId,
    text: BlobText,
}

/// The summary in use when the view was last painted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Seen {
    leaf: Option<TurnId>,
    /// How many there were; a new one says so where it stands.
    roots: usize,
    root: Option<ContextRootId>,
}

impl Seen {
    /// `None` until the whole history is there.
    pub(crate) fn of(view: &SessionView) -> Option<Self> {
        (view.sync == SyncState::Live).then(|| Self {
            leaf: view.active_leaf,
            roots: view.summaries.roots.len(),
            root: view.current_root().map(|root| root.id),
        })
    }

    /// What an undo or redo since then changed.
    pub(crate) fn notice(self, view: &SessionView) -> Option<&'static str> {
        let now = Self::of(view)?;
        (now.leaf == self.leaf && now.roots == self.roots)
            .then(|| client_present::root_changed(view, self.root))?
    }
}

impl Ui<'_> {
    pub(super) async fn summarise(&mut self, ask: SummariseText) -> Result<(), Error> {
        let focus = match ask {
            SummariseText::Ask(focus) => focus,
            SummariseText::FocusTooLong => return self.tell(SummariseText::too_long()).await,
        };
        let session = self.session;
        let ask = Mutation::Summarise { session, focus };
        self.intent(Intent::Mutate(ask)).await
    }

    pub(super) async fn undo_summary(&mut self) -> Result<(), Error> {
        self.select_root(SessionView::undo_root, client_present::undo_unavailable)
            .await
    }

    pub(super) async fn redo_summary(&mut self) -> Result<(), Error> {
        self.select_root(SessionView::redo_root, client_present::redo_unavailable)
            .await
    }

    async fn select_root(
        &mut self,
        choice: fn(&SessionView) -> Option<ContextChoice>,
        unavailable: fn(&SessionView) -> &'static str,
    ) -> Result<(), Error> {
        let snapshot = self.client.handle().snapshot();
        let Some(view) = snapshot.session(self.session) else {
            return self.tell(client_present::no_summary()).await;
        };
        let Some(choice) = choice(view) else {
            return self.tell(unavailable(view)).await;
        };
        let select = Mutation::SelectContextRoot {
            session: self.session,
            turn: choice.turn,
            root: choice.root,
        };
        self.intent(Intent::Mutate(select)).await
    }

    /// `/summary`: the text the model reads instead of the older messages.
    pub(super) async fn print_summary(&mut self) -> Result<(), Error> {
        if self.summaries.reading.is_some() {
            return self.tell("Still reading").await;
        }
        let snapshot = self.client.handle().snapshot();
        let view = snapshot.session(self.session).cloned();
        let shown = view.as_deref().and_then(|view| {
            let root = view.readable_root()?;
            Some((view, root, client_present::root_text(view, root)?))
        });
        let Some((view, root, text)) = shown else {
            return self.tell(client_present::no_summary()).await;
        };
        let blob = match text {
            ContentView::Inline(text) => {
                let lines = output::summary_lines(view, root, &text);
                return self.tell(&lines.join("\n")).await;
            }
            ContentView::Blob { blob, .. } => blob,
        };
        let chunk = snapshot
            .connection(self.master)
            .and_then(|connection| connection.max_blob_chunk);
        let started = chunk.and_then(|chunk| {
            let mut text = BlobText::new(self.session, blob, chunk).ok()?;
            let step = text.start().ok()?;
            Some((text, step))
        });
        match started {
            Some((text, step)) => self.read_summary(root.id, text, step).await,
            None => self.tell(UNREADABLE).await,
        }
    }

    async fn read_summary(
        &mut self,
        root: ContextRootId,
        text: BlobText,
        step: BlobTextStep,
    ) -> Result<(), Error> {
        let read = match step {
            BlobTextStep::Read(read) => read,
            BlobTextStep::Done(text) => {
                let snapshot = self.client.handle().snapshot();
                let shown = snapshot
                    .session(self.session)
                    .and_then(|view| Some((view, view.summaries.root(root)?)));
                let lines = shown.map(|(view, root)| output::summary_lines(view, root, &text));
                return self.tell(&lines.unwrap_or_default().join("\n")).await;
            }
        };
        match self.client.handle().intent(Intent::Read(read)) {
            Ok(intent) => {
                self.summaries.reading = Some(Reading { intent, root, text });
                Ok(())
            }
            Err(_) => self.tell(UNREADABLE).await,
        }
    }

    /// Takes the answer to a request about summaries, if `id` is one.
    pub(in crate::tui) async fn on_summaries(
        &mut self,
        id: IntentId,
        status: &IntentStatus,
    ) -> Result<(), Error> {
        if let IntentStatus::Completed(IntentReply::Enqueued(item, _)) = status
            && self.pending.contains(&id)
            && matches!(item.kind, ItemKind::Summarise | ItemKind::SelectContextRoot)
        {
            self.summaries.asked.insert(*item.id.id());
            let snapshot = self.client.handle().snapshot();
            let waits = snapshot
                .session(self.session)
                .is_some_and(|view| view.status == SessionStatus::Running);
            if item.kind == ItemKind::Summarise && waits {
                self.tell(client_present::summary_waits()).await?;
            }
        }
        let ended = !matches!(status, IntentStatus::Queued | IntentStatus::Uncertain);
        let reading = &mut self.summaries.reading;
        let Some(mut read) = reading.take_if(|read| read.intent == id && ended) else {
            return Ok(());
        };
        let step = match status {
            IntentStatus::Completed(IntentReply::BlobChunk(chunk)) => {
                read.text.push(chunk.clone()).ok()
            }
            _ => None,
        };
        match step {
            Some(step) => self.read_summary(read.root, read.text, step).await,
            None => self.tell(UNREADABLE).await,
        }
    }

    /// Gives up on a text whose answer may have been missed.
    pub(in crate::tui) async fn missed_summary(&mut self) -> Result<(), Error> {
        match self.summaries.reading.take() {
            Some(_) => self.tell(UNREADABLE).await,
            None => Ok(()),
        }
    }

    /// Reports refusals of what was asked here, and undos and redos of any client.
    pub(in crate::tui) async fn follow_summaries(
        &mut self,
        view: Option<&SessionView>,
        queue: Option<&QueueView>,
    ) -> Result<(), Error> {
        let mut refusals = Vec::new();
        self.summaries.asked.retain(|item| {
            let row = queue.and_then(|queue| queue.row(*item));
            let Some(row) = row.filter(|row| row.item.state.is_over()) else {
                return true;
            };
            refusals.extend(summary_refusal(&row.item));
            false
        });
        for refusal in refusals {
            self.tell(&crate::error::sentences(&refusal)).await?;
        }
        if let Some(view) = view
            && let Some(seen) = Seen::of(view)
        {
            let before = self.summaries.seen.replace(seen);
            if let Some(notice) = before.and_then(|before| before.notice(view)) {
                self.tell(notice).await?;
            }
        }
        Ok(())
    }

    async fn tell(&self, text: &str) -> Result<(), Error> {
        self.send(RenderMsg::Notice(text.to_owned())).await
    }
}
