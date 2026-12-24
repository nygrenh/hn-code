//! Sends requests for summaries, follows their refusals and reads long texts.
use crate::prelude::*;

use std::collections::HashSet;
use std::sync::Arc;

use client_present::SummariseText;
use client_state::re_exports::SessionId;
use client_state::view::{
    BlobText, BlobTextStep, ContentView, ContextSeed, Intent, IntentId, IntentReply, IntentStatus,
    ItemKind, Mutation, Q,
};
use iced::Task;

use crate::app::{App, Event, Message};
use crate::conversation::keys::RowId;

use super::{Key, SummaryMsg, Text, busy, waits};

impl App {
    /// Applies a marker event or a request for a summary.
    pub(crate) fn summary_update(&mut self, message: SummaryMsg) -> Task<Message> {
        match message {
            SummaryMsg::Ask(focus) => {
                self.context_open = false;
                if self.summarise_blocked().is_none()
                    && let Some(session) = self.active
                    && let Some(id) =
                        self.submit_id(Intent::Mutate(Mutation::Summarise { session, focus }))
                {
                    self.summaries.asked.insert(id, session);
                    self.scroll.jump_to_end();
                }
            }
            SummaryMsg::Select(session, choice) => {
                if waits(&self.model, session, ItemKind::SelectContextRoot) {
                    return Task::none();
                }
                let select = Mutation::SelectContextRoot {
                    session,
                    turn: choice.turn,
                    root: choice.root,
                };
                if let Some(id) = self.submit_id(Intent::Mutate(select)) {
                    self.summaries.asked.insert(id, session);
                }
            }
            SummaryMsg::Ready(key, doc) => {
                if let Some(text @ Text::Parsing) = self.summaries.texts.get_mut(&key) {
                    *text = doc.map_or(Text::Failed, Text::Ready);
                }
            }
        }
        Task::none()
    }

    /// Why no summary can be asked for now.
    pub(crate) fn summarise_blocked(&self) -> Option<&'static str> {
        let Some(session) = self.active else {
            return Some("Select a session first");
        };
        if self.sink.is_none() {
            return Some("Connect hn-code first");
        }
        let view = self.model.transcript(session);
        match view.filter(|view| !view.turns.is_empty()) {
            None => Some("There is nothing to summarise yet"),
            Some(view) => busy(&self.model, view).then(client_present::summarise_running),
        }
    }

    /// Sends the summary that the composer text asks for.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalState`] with the reason why it cannot be asked for now.
    pub(crate) fn summarise_typed(
        &mut self,
        session: Q<SessionId>,
        ask: SummariseText,
    ) -> Result<IntentId, Error> {
        let focus = match ask {
            SummariseText::Ask(focus) => focus,
            SummariseText::FocusTooLong => {
                return Err(gui_err!(LocalState, SummariseText::too_long()));
            }
        };
        if let Some(why) = self.summarise_blocked() {
            return Err(gui_err!(LocalState, why));
        }
        let id = self.try_submit(Intent::Mutate(Mutation::Summarise { session, focus }))?;
        self.summaries.asked.insert(id, session);
        Ok(id)
    }

    /// Tells refusals of what was asked here, and reads the long texts of open markers.
    pub(crate) fn summaries_sync(&mut self) {
        let model = Arc::clone(&self.model);
        let mut refusals = Vec::new();
        self.summaries.queued.retain(|(session, item)| {
            let queue = model.queue(*session);
            let row = queue.and_then(|queue| queue.row(*item));
            let Some(row) = row.filter(|row| row.item.state.is_over()) else {
                return true;
            };
            let refusal = client_present::summary_refusal(&row.item);
            refusals.extend(refusal.map(|wording| Event::Refused(*session, wording)));
            false
        });
        for refusal in refusals {
            self.report(refusal);
        }
        self.summary_texts_sync();
    }

    fn summary_texts_sync(&mut self) {
        let Some(session) = self.active.filter(|_| self.sink.is_some()) else {
            return;
        };
        let wanted = self.wanted_texts(session);
        // Closed markers free their text.
        let texts = &mut self.summaries.texts;
        texts.retain(|key, _| wanted.iter().any(|(wanted, _)| wanted == key));
        let Some(chunk) = self.edit_chunk(session) else {
            // Not negotiated yet; the next snapshot tries again.
            return;
        };
        for (key, content) in wanted {
            if self.summaries.texts.contains_key(&key) {
                continue;
            }
            let started = BlobText::new(session, content, chunk).ok();
            let started = started.and_then(|mut reader| Some((reader.start().ok()?, reader)));
            let text = started.map_or(Text::Failed, |(step, reader)| {
                self.summary_step(Box::new(reader), step)
            });
            self.summaries.texts.insert(key, text);
        }
    }

    /// Open markers of `session` whose text is too long to come with its events.
    fn wanted_texts(&self, session: Q<SessionId>) -> Vec<(Key, client_state::view::BlobRefView)> {
        let Some(view) = self.model.transcript(session) else {
            return Vec::new();
        };
        let open: HashSet<_> = self
            .toggled
            .iter()
            .filter(|key| key.session == session)
            .filter_map(|key| match key.row {
                RowId::Root(root) => Some(root),
                _ => None,
            })
            .collect();
        let roots = open
            .into_iter()
            .filter_map(|id| match &view.summaries.root(id)?.seed {
                ContextSeed::Summary {
                    text: ContentView::Blob { blob, .. },
                    ..
                } => Some(((session, id), blob.clone())),
                ContextSeed::Summary { .. } | ContextSeed::Plan => None,
            });
        roots.collect()
    }

    fn summary_step(&self, reader: Box<BlobText>, step: BlobTextStep) -> Text {
        let BlobTextStep::Read(read) = step else {
            // A summary is never empty.
            return Text::Failed;
        };
        let sent = self
            .sink
            .as_ref()
            .map(|sink| sink.submit(Intent::Read(read)));
        match sent {
            Some(Ok(intent)) => Text::Reading { intent, reader },
            Some(Err(_)) | None => Text::Failed,
        }
    }

    /// Takes the answer to a request about summaries, if `id` is one.
    pub(crate) fn summary_observe(&mut self, id: IntentId, status: &IntentStatus) -> Task<Message> {
        if matches!(
            status,
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_)
        ) {
            return Task::none();
        }
        if let Some(session) = self.summaries.asked.remove(&id) {
            if let IntentStatus::Completed(IntentReply::Enqueued(item, _)) = status {
                self.summaries.queued.insert((session, *item.id.id()));
            }
            return Task::none();
        }
        let texts = &mut self.summaries.texts;
        let waiting = texts.iter().find_map(|(key, text)| {
            matches!(text, Text::Reading { intent, .. } if *intent == id).then_some(*key)
        });
        let Some(key) = waiting else {
            return Task::none();
        };
        let Some(Text::Reading { mut reader, .. }) = texts.remove(&key) else {
            return Task::none();
        };
        let step = match status {
            IntentStatus::Completed(IntentReply::BlobChunk(chunk)) => {
                reader.push(chunk.clone()).ok()
            }
            _ => None,
        };
        let (next, task) = match step {
            Some(BlobTextStep::Done(text)) => (Text::Parsing, parse(key, text)),
            Some(step) => (self.summary_step(reader, step), Task::none()),
            None => (Text::Failed, Task::none()),
        };
        self.summaries.texts.insert(key, next);
        task
    }

    /// Ends the reads whose replies may be among missed events.
    pub(crate) fn summaries_missed(&mut self) {
        for text in self.summaries.texts.values_mut() {
            if matches!(text, Text::Reading { .. }) {
                *text = Text::Failed;
            }
        }
    }
}

fn parse(key: Key, text: String) -> Task<Message> {
    Task::perform(
        async move {
            let parse = move || Arc::new(crate::ui::parse_markdown(&text));
            tokio::task::spawn_blocking(parse).await.ok()
        },
        move |doc| Message::Summary(SummaryMsg::Ready(key, doc)),
    )
}
