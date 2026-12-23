//! The complete source of a script whose call came with only a preview.
use crate::prelude::*;

use std::collections::HashSet;
use std::sync::Arc;

use client_state::view::{
    BlobText, BlobTextStep, ContentView, Intent, IntentId, IntentReply, IntentStatus,
};
use iced::Task;

use crate::app::{App, Message};
use crate::approvals::CallKey;
use crate::conversation::prepared::cut;

use super::ScriptMsg;

/// A verified source, split for the line hints of its calls.
#[derive(Debug)]
pub(crate) struct ScriptSource {
    pub(crate) title: String,
    pub(crate) text: Arc<str>,
    lines: Vec<String>,
}

impl ScriptSource {
    /// Parses complete arguments; may take long, so it runs off the UI thread.
    pub(crate) fn new(args: &str) -> Option<Self> {
        let text = client_present::source_in(args)?;
        Some(Self {
            title: client_present::script_title(&text),
            lines: text.lines().map(|line| cut(line.trim())).collect(),
            text: text.into(),
        })
    }

    /// The hinted line, clamped to the source.
    pub(super) fn line(&self, hint: u32) -> Option<String> {
        let at = usize::try_from(hint.max(1)).ok()?.min(self.lines.len());
        let text = self.lines.get(at.checked_sub(1)?)?;
        Some(format!("Line {at}: {text}"))
    }
}

/// How far reading one script's source is.
#[derive(Debug)]
pub(crate) enum Source {
    Reading {
        intent: IntentId,
        reader: Box<BlobText>,
    },
    /// Read and verified; being parsed.
    Parsing,
    Ready(Arc<ScriptSource>),
    Failed,
}

impl Source {
    pub(crate) fn ready(&self) -> Option<&ScriptSource> {
        match self {
            Self::Ready(source) => Some(source),
            Self::Reading { .. } | Self::Parsing | Self::Failed => None,
        }
    }
}

impl App {
    /// Reads the sources that open rows and visible cards need, one at a time.
    pub(super) fn source_sync(&mut self) {
        let Some(session) = self.active.filter(|_| self.sink.is_some()) else {
            return;
        };
        let wanted = self.wanted_sources(session);
        // Closed rows free their text.
        self.scripts.sources.retain(|key, _| wanted.contains(key));
        let busy = |source: &Source| matches!(source, Source::Reading { .. });
        if self.scripts.sources.values().any(busy) {
            return;
        }
        let Some(chunk) = self.edit_chunk(session) else {
            // Not negotiated yet; the next snapshot tries again.
            return;
        };
        for key in wanted {
            if self.scripts.sources.contains_key(&key) {
                continue;
            }
            let source = self.source_start(key, chunk).unwrap_or(Source::Failed);
            let reading = busy(&source);
            self.scripts.sources.insert(key, source);
            if reading {
                return;
            }
        }
    }

    /// Scripts held only as a preview whose source is on screen.
    fn wanted_sources(
        &self,
        session: client_state::view::Q<client_state::re_exports::SessionId>,
    ) -> HashSet<CallKey> {
        let Some(view) = self.model.transcript(session) else {
            return HashSet::new();
        };
        let open = self.scripts.open().filter(|key| key.0 == session).copied();
        let asked = self.shown_approvals(session).into_iter().filter_map(|key| {
            let script = self.approval_call(key)?.origin.parent()?;
            Some((session, script))
        });
        open.chain(asked)
            .filter(|key| {
                view.tool_call(key.1)
                    .is_some_and(|(_, call)| matches!(call.args, ContentView::Blob { .. }))
            })
            .collect()
    }

    fn source_start(&self, key: CallKey, chunk: u32) -> Result<Source, Error> {
        let missing = || gui_err!(Runtime, "script is gone");
        let view = self.model.transcript(key.0).ok_or_else(missing)?;
        let (_, call) = view.tool_call(key.1).ok_or_else(missing)?;
        let ContentView::Blob { blob, .. } = &call.args else {
            return Err(missing());
        };
        let unreadable =
            |error: client_state::Error| gui_err!(Runtime, "script cannot be read", error);
        let mut reader = BlobText::new(key.0, blob.clone(), chunk).map_err(unreadable)?;
        let step = reader.start().map_err(unreadable)?;
        self.source_step(Box::new(reader), step)
    }

    fn source_step(&self, reader: Box<BlobText>, step: BlobTextStep) -> Result<Source, Error> {
        match step {
            BlobTextStep::Read(read) => {
                let sink = self
                    .sink
                    .as_ref()
                    .ok_or_else(|| gui_err!(Runtime, "not connected"))?;
                let intent = sink.submit(Intent::Read(read))?;
                Ok(Source::Reading { intent, reader })
            }
            // Arguments without a byte hold no source.
            BlobTextStep::Done(_) => Err(gui_err!(Runtime, "script is empty")),
        }
    }

    /// Takes the range a read returned, then asks for the next or parses the whole.
    pub(crate) fn source_observe(&mut self, id: IntentId, status: &IntentStatus) -> Task<Message> {
        if matches!(
            status,
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_)
        ) {
            return Task::none();
        }
        let waiting = self.scripts.sources.iter().find_map(|(key, source)| {
            matches!(source, Source::Reading { intent, .. } if *intent == id).then_some(*key)
        });
        let Some(key) = waiting else {
            return Task::none();
        };
        let Some(Source::Reading { mut reader, .. }) = self.scripts.sources.remove(&key) else {
            return Task::none();
        };
        let step = match status {
            IntentStatus::Completed(IntentReply::BlobChunk(chunk)) => {
                reader.push(chunk.clone()).ok()
            }
            _ => None,
        };
        let (next, task) = match step {
            Some(BlobTextStep::Done(text)) => (Source::Parsing, parse(key, text)),
            Some(step) => (
                self.source_step(reader, step).unwrap_or(Source::Failed),
                Task::none(),
            ),
            None => (Source::Failed, Task::none()),
        };
        self.scripts.sources.insert(key, next);
        task
    }

    /// Keeps the parsed source while its row still waits for it.
    pub(super) fn source_ready(&mut self, key: CallKey, parsed: Option<Arc<ScriptSource>>) {
        if let Some(source @ Source::Parsing) = self.scripts.sources.get_mut(&key) {
            *source = parsed.map_or(Source::Failed, Source::Ready);
        }
    }
}

fn parse(key: CallKey, text: String) -> Task<Message> {
    Task::perform(
        async move {
            let parse = move || ScriptSource::new(&text).map(Arc::new);
            tokio::task::spawn_blocking(parse).await.ok().flatten()
        },
        move |parsed| Message::Script(ScriptMsg::SourceReady(key, parsed)),
    )
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn hints_outside_the_source_are_clamped() {
        let source = ScriptSource::new(r##"{"code":"# Rename it\n  await b()"}"##).unwrap();
        assert_eq!(source.title, "Rename it");
        assert_eq!(source.line(2).as_deref(), Some("Line 2: await b()"));
        assert_eq!(source.line(90).as_deref(), Some("Line 2: await b()"));
        assert_eq!(source.line(0).as_deref(), Some("Line 1: # Rename it"));
        assert!(ScriptSource::new("not json").is_none());
    }
}
