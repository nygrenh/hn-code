//! The calls panel's state: the script it shows, one page of it, and the reads in flight.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_present::{Case, ScriptPages, ToolKind};
use client_state::re_exports::{SessionId, ToolCallId};
use client_state::view::{
    BlobText, BlobTextStep, ContentView, Fetch, IntentFailure, IntentId, IntentReply, IntentStatus,
    Q, ReadRequest, Remote, ScriptRowView, SessionView, ToolCallView,
};
use tui_inline::CallsPanel;

/// Calls on screen at once.
const WINDOW: usize = 8;
/// How often an open panel looks for new calls.
pub(super) const REFRESH: Duration = Duration::from_secs(1);

/// The open panel.
#[derive(Debug)]
pub(crate) struct Calls {
    pages: ScriptPages,
    /// The request of the page held or asked for, and what came of it.
    page: Option<(ReadRequest, Remote<Arc<IntentReply>>)>,
    reading: Option<IntentId>,
    source: Option<SourceRead>,
}

/// A script's complete arguments being read for printing.
#[derive(Debug)]
struct SourceRead {
    intent: Option<IntentId>,
    reader: Box<BlobText>,
}

/// What printing the source needs next.
#[derive(Debug)]
pub(crate) enum SourceStep {
    Print(String),
    Read(ReadRequest),
    Unavailable,
}

/// The active branch's scripts, oldest first.
fn scripts(view: &SessionView) -> impl DoubleEndedIterator<Item = &ToolCallView> {
    let turns = view
        .active_path
        .iter()
        .filter_map(|id| view.turns.iter().find(|turn| turn.id == *id));
    turns
        .flat_map(|turn| turn.tool_calls().collect::<Vec<_>>())
        .filter(|call| client_present::tool_kind(&call.tool) == ToolKind::Script)
}

/// The newest script, or the one before or after `from`.
pub(crate) fn neighbour(
    view: &SessionView,
    from: Option<ToolCallId>,
    later: bool,
) -> Option<ToolCallId> {
    let mut all = scripts(view).map(|call| call.id);
    match from {
        None => all.next_back(),
        Some(from) if later => all.skip_while(|id| *id != from).nth(1),
        Some(from) => all.take_while(|id| *id != from).last(),
    }
}

impl Calls {
    pub(crate) fn new(session: Q<SessionId>, script: ToolCallId) -> Self {
        Self {
            pages: ScriptPages::new(session, script, WINDOW),
            page: None,
            reading: None,
            source: None,
        }
    }

    pub(crate) const fn script(&self) -> ToolCallId {
        self.pages.script()
    }

    fn held(&self) -> Remote<Arc<IntentReply>> {
        self.page
            .as_ref()
            .filter(|(request, _)| *request == self.pages.request())
            .map(|(_, held)| held.clone())
            .unwrap_or_default()
    }

    /// The page read to send now; its predecessor's rows stay while it refreshes.
    pub(crate) fn due(&mut self, view: &SessionView, now: Instant) -> Option<ReadRequest> {
        let (_, call) = view.tool_call(self.script())?;
        let mut held = self.held();
        let request = self.pages.due(call, &held, now)?;
        held.fetch = Fetch::InFlight;
        self.page = Some((request.clone(), held));
        Some(request)
    }

    /// Records the read sent for the last request; `None` fails it.
    pub(crate) fn sent(&mut self, id: Option<IntentId>) {
        self.reading = id;
        if let (None, Some((_, held))) = (id, &mut self.page) {
            held.fetch = Fetch::Failed(IntentFailure::NotConnected);
        }
    }

    /// Takes an answer; `true` when it was the page's.
    pub(crate) fn observe(&mut self, id: IntentId, status: &IntentStatus) -> bool {
        let Some((_, held)) = self.page.as_mut().filter(|_| self.reading == Some(id)) else {
            return false;
        };
        match status {
            IntentStatus::Completed(reply @ IntentReply::Children(_)) => {
                held.value = Some(Arc::new(reply.clone()));
                held.fetch = Fetch::Idle;
            }
            IntentStatus::Failed(failure) => held.fetch = Fetch::Failed(failure.clone()),
            _ => return false,
        }
        self.reading = None;
        true
    }

    pub(crate) fn earlier(&mut self) {
        self.pages.back();
    }

    pub(crate) fn later(&mut self) {
        if let Some(IntentReply::Children(page)) = self.held().value.as_deref() {
            self.pages.forward(page);
        }
    }

    /// Reads the page again unless a read runs.
    pub(crate) fn reload(&mut self) {
        self.pages.retry();
    }

    /// Starts printing the source; `None` while a read for it runs.
    pub(crate) fn print(
        &mut self,
        view: &SessionView,
        session: Q<SessionId>,
        chunk: Option<u32>,
    ) -> Option<SourceStep> {
        if self.source.is_some() {
            return None;
        }
        let (_, call) = view.tool_call(self.script())?;
        let ContentView::Blob { blob, .. } = &call.args else {
            return Some(
                client_present::script_source(call)
                    .map_or(SourceStep::Unavailable, SourceStep::Print),
            );
        };
        let started = chunk.and_then(|chunk| {
            let mut reader = BlobText::new(session, blob.clone(), chunk).ok()?;
            let step = reader.start().ok()?;
            Some((reader, step))
        });
        Some(match started {
            Some((reader, step)) => self.source_step(Box::new(reader), step),
            None => SourceStep::Unavailable,
        })
    }

    fn source_step(&mut self, reader: Box<BlobText>, step: BlobTextStep) -> SourceStep {
        match step {
            BlobTextStep::Read(read) => {
                self.source = Some(SourceRead {
                    intent: None,
                    reader,
                });
                SourceStep::Read(read)
            }
            BlobTextStep::Done(text) => {
                client_present::source_in(&text).map_or(SourceStep::Unavailable, SourceStep::Print)
            }
        }
    }

    /// Records the source read sent; `None` gives it up.
    pub(crate) fn source_sent(&mut self, id: Option<IntentId>) {
        match (id, &mut self.source) {
            (Some(id), Some(source)) => source.intent = Some(id),
            (_, source) => *source = None,
        }
    }

    /// Takes the answer to a source read; `None` when `id` is another's or still runs.
    pub(crate) fn observe_source(
        &mut self,
        id: IntentId,
        status: &IntentStatus,
    ) -> Option<SourceStep> {
        self.source
            .as_ref()
            .filter(|read| read.intent == Some(id))?;
        if matches!(status, IntentStatus::Queued | IntentStatus::Uncertain) {
            return None;
        }
        let mut reader = self.source.take()?.reader;
        let step = match status {
            IntentStatus::Completed(IntentReply::BlobChunk(chunk)) => {
                reader.push(chunk.clone()).ok()
            }
            _ => None,
        };
        Some(step.map_or(SourceStep::Unavailable, |step| {
            self.source_step(reader, step)
        }))
    }

    /// The panel as drawn; `None` when the script left the view.
    pub(crate) fn panel(&self, view: &SessionView) -> Option<CallsPanel> {
        let (_, call) = view.tool_call(self.script())?;
        let title = client_present::script_source(call)
            .map(|source| client_present::script_title(&source))
            .unwrap_or_default();
        let panel = CallsPanel::new(format!("script calls · {title}"));
        let held = self.held();
        let failed = matches!(held.fetch, Fetch::Failed(_));
        let Some(IntentReply::Children(page)) = held.value.as_deref() else {
            return Some(panel.with_note(if failed {
                "the calls could not be read"
            } else {
                "reading the calls…"
            }));
        };
        let shown = self.pages.rows(page.rows.len());
        let rows = page.rows.get(shown).unwrap_or_default();
        let mut note = match (rows.first(), rows.last()) {
            (Some(first), Some(last)) => format!(
                "calls {}–{} of {}",
                first.ordinal().saturating_add(1),
                last.ordinal().saturating_add(1),
                page.total
            ),
            _ => String::from("no calls yet"),
        };
        if failed {
            note.push_str(" · could not be refreshed");
        }
        Some(
            panel
                .with_rows(rows.iter().map(row_text).collect())
                .with_note(note),
        )
    }
}

fn row_text(row: &ScriptRowView) -> String {
    let kind = client_present::tool_kind(&row.tool);
    let verb = if row.started || row.status.is_some() {
        client_present::tool_verb(kind, row.status.is_some())
    } else {
        client_present::tool_request(kind)
    };
    let subject = client_present::row_subject(row);
    let subject = subject.lines().next().unwrap_or_default();
    let state = match row.status {
        Some(status) => client_present::tool_status(status).headline(Case::Lower),
        None if row.started => String::from("running"),
        None => String::from("waiting"),
    };
    let took = row
        .duration_ms
        .map(|ms| format!(" · {}", client_present::duration(ms)))
        .unwrap_or_default();
    let number = row.ordinal().saturating_add(1);
    format!("{number:>3}. {verb} {subject}  ({state}{took})")
}
