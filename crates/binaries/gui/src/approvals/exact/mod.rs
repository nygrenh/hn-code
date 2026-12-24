//! Exact arguments of the approvals on screen whose cards hold only a preview.
use crate::prelude::*;

use std::sync::Arc;

use client_present::ProposedChange;
use client_state::view::{
    BlobTextStep, DiffSummaryView, Intent, IntentFailure, IntentId, IntentStatus, json_str_field,
};
use iced::Task;

use crate::app::{App, Message};
use crate::diff::{self, DiffLine};

use super::{ApprovalMsg, Key};

pub(crate) use reader::Reader;

mod reader;

/// Lines laid out at most; the rest is offered as a copy.
pub(crate) const MAX_ROWS: usize = 400;
/// Characters kept of one shown line.
const MAX_COLUMNS: usize = 2_000;
/// Changes larger than this are shown as text, not compared.
const MAX_DIFF_BYTES: usize = 256 * 1024;

/// A verified diff or verified arguments, cut to what a card lays out.
#[derive(Debug)]
pub(crate) struct ExactArgs {
    /// The stored diff; the fields that hold arguments are then empty.
    pub(crate) proposed: Option<ProposedChange>,
    /// The command, path or pattern.
    pub(crate) subject: String,
    /// Where a command starts, unless in the project's top folder.
    pub(crate) folder: Option<String>,
    /// The change an edit or write makes.
    pub(crate) change: Vec<DiffLine>,
    /// A long command, or the raw arguments when nothing shorter says it all.
    pub(crate) text: Arc<str>,
    /// Lines left out of `change` or `text`.
    pub(crate) hidden: usize,
    /// All of what is shown, for copying.
    pub(crate) whole: Arc<str>,
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(MAX_COLUMNS) {
        Some((end, _)) => format!("{}…", line.get(..end).unwrap_or_default()),
        None => line.to_owned(),
    }
}

impl ExactArgs {
    /// Reads a stored diff; may take long, so it runs off the UI thread.
    pub(crate) fn proposed(summary: &DiffSummaryView, whole: &str) -> Option<Self> {
        let change = ProposedChange::read(whole, summary, MAX_ROWS)?;
        Some(Self {
            subject: change.path().to_owned(),
            folder: None,
            change: Vec::new(),
            text: "".into(),
            hidden: change.hidden(),
            whole: whole.into(),
            proposed: Some(change),
        })
    }

    /// Parses and compares; may take long, so it runs off the UI thread.
    pub(crate) fn new(tool: &str, whole: &str) -> Self {
        let subject = client_present::args_subject(tool, whole);
        let folder = client_present::args_folder(tool, whole);
        let field = |name| json_str_field(whole, name);
        let change = match client_present::tool_kind(tool) {
            _ if whole.len() > MAX_DIFF_BYTES => None,
            client_present::ToolKind::Edit => field("old").zip(field("new")),
            client_present::ToolKind::Write => field("content").map(|new| (String::new(), new)),
            _ => None,
        };
        let mut change = change
            .map(|(before, after)| diff::between(&before, &after))
            .unwrap_or_default();
        let kind = client_present::tool_kind(tool);
        let run = kind == client_present::ToolKind::Run;
        // The text of a file too large to compare reads better than its JSON.
        let content = (kind == client_present::ToolKind::Write && change.is_empty())
            .then(|| field("content"))
            .flatten();
        let whole = content.as_deref().unwrap_or(whole);
        let short = subject.len() <= MAX_COLUMNS && !subject.contains('\n');
        let (subject, source) = match (run, short) {
            _ if !change.is_empty() => (cut(&subject), None),
            (true, true) if !subject.is_empty() => (subject, None),
            (true, false) => (String::new(), Some(subject)),
            _ => (cut(&subject), Some(whole.to_owned())),
        };
        let (text, hidden) = match source {
            Some(source) => {
                let mut lines = source.lines();
                let shown: Vec<String> = lines.by_ref().take(MAX_ROWS).map(cut).collect();
                (shown.join("\n"), lines.count())
            }
            None => {
                let hidden = change.len().saturating_sub(MAX_ROWS);
                change.truncate(MAX_ROWS);
                for (_, line) in &mut change {
                    *line = cut(line);
                }
                (String::new(), hidden)
            }
        };
        Self {
            subject,
            folder,
            change,
            text: text.into(),
            hidden,
            whole: whole.into(),
            proposed: None,
        }
    }
}

/// How far reading one approval's diff or arguments is.
#[derive(Debug)]
pub(crate) enum Exact {
    Reading {
        intent: IntentId,
        reader: Reader,
    },
    /// Read and verified; being parsed.
    Parsing {
        diff: bool,
    },
    Ready(Arc<ExactArgs>),
    Failed,
}

impl Exact {
    /// Whether the stored diff is still on its way.
    pub(crate) const fn awaits_diff(&self) -> bool {
        matches!(
            self,
            Self::Parsing { diff: true }
                | Self::Reading {
                    reader: Reader::Diff(..),
                    ..
                }
        )
    }

    const fn is_reading(&self) -> bool {
        matches!(self, Self::Reading { .. })
    }
}

impl App {
    /// Follows the cards and script pages on screen with their reads.
    pub(crate) fn approvals_sync(&mut self) {
        self.exact_sync();
        self.scripts_sync(std::time::Instant::now());
    }

    /// Reads the diff or arguments of the first card on screen that lacks them; one at a time.
    pub(super) fn exact_sync(&mut self) {
        let Some(session) = self.active.filter(|_| self.sink.is_some()) else {
            return;
        };
        let shown = self.shown_approvals(session);
        // Answered and paged-away cards free their text.
        self.approvals.exact.retain(|key, _| shown.contains(key));
        if self.approvals.exact.values().any(Exact::is_reading) {
            return;
        }
        for key in shown {
            if self.approvals.exact.contains_key(&key) {
                continue;
            }
            let Some(chunk) = self.edit_chunk(session) else {
                // Not negotiated yet; the next snapshot tries again.
                return;
            };
            let Some(exact) = self.exact_start(key, chunk) else {
                continue;
            };
            let reading = exact.is_reading();
            self.approvals.exact.insert(key, exact);
            if reading {
                return;
            }
        }
    }

    /// Starts on the stored diff, else on the arguments; `None` when the card has all it shows.
    fn exact_start(&self, key: Key, chunk: u32) -> Option<Exact> {
        let approval = self.approval_call(key)?.approval.as_ref()?;
        let Some(diff) = &approval.proposed_diff else {
            return self.exact_args(key, chunk);
        };
        let exact = Reader::diff(key.0, diff, chunk)
            .map_err(|error| gui_err!(Runtime, "change cannot be read", error))
            .and_then(|(reader, step)| self.exact_step(reader, step));
        Some(exact.unwrap_or_else(|_| self.exact_fallback(key)))
    }

    /// Starts on the arguments; `None` when they came inline.
    fn exact_args(&self, key: Key, chunk: u32) -> Option<Exact> {
        let call = self.approval_call(key)?;
        let started = Reader::args(key.0, call, call.approval.as_ref()?, chunk)?;
        let exact = started
            .map_err(|error| gui_err!(Runtime, "approval arguments cannot be read", error))
            .and_then(|(reader, step)| self.exact_step(reader, step));
        Some(exact.unwrap_or(Exact::Failed))
    }

    /// Without its diff a card shows the complete arguments, which may have to be read first.
    fn exact_fallback(&self, key: Key) -> Exact {
        self.edit_chunk(key.0)
            .and_then(|chunk| self.exact_args(key, chunk))
            .unwrap_or(Exact::Failed)
    }

    fn exact_step(&self, reader: Reader, step: BlobTextStep) -> Result<Exact, Error> {
        match step {
            BlobTextStep::Read(read) => {
                let sink = self
                    .sink
                    .as_ref()
                    .ok_or_else(|| gui_err!(Runtime, "not connected"))?;
                let intent = sink.submit(Intent::Read(read))?;
                Ok(Exact::Reading { intent, reader })
            }
            // Neither a diff nor arguments are ever empty.
            BlobTextStep::Done(_) => Err(gui_err!(Runtime, "nothing to read")),
        }
    }

    /// Ends the reads whose replies may be among missed events, as if the connection was lost.
    pub(crate) fn reads_missed(&mut self) -> Task<Message> {
        let lost = IntentStatus::Failed(IntentFailure::ConnectionLost);
        let cards = self.approvals.exact.values().filter_map(|exact| {
            let Exact::Reading { intent, .. } = exact else {
                return None;
            };
            Some(*intent)
        });
        // Collected first: a card may start another read in place of the lost one.
        let cards: Vec<_> = cards.collect();
        let sources: Vec<_> = self.scripts.reading().collect();
        let mut tasks: Vec<_> = Vec::new();
        for id in cards {
            tasks.push(self.exact_observe(id, &lost));
        }
        for id in sources {
            tasks.push(self.source_observe(id, &lost));
        }
        if let Some(id) = self.layers.queue_edit().and_then(|edit| edit.waiting()) {
            self.edit_observe(id, &lost);
        }
        self.files_missed();
        self.summaries_missed();
        Task::batch(tasks)
    }

    /// Takes the range a read returned, then asks for the next or parses the whole.
    pub(crate) fn exact_observe(&mut self, id: IntentId, status: &IntentStatus) -> Task<Message> {
        if matches!(
            status,
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_)
        ) {
            return Task::none();
        }
        let waiting = self.approvals.exact.iter().find_map(|(key, exact)| {
            matches!(exact, Exact::Reading { intent, .. } if *intent == id).then_some(*key)
        });
        let Some(key) = waiting else {
            return Task::none();
        };
        let Some(Exact::Reading { mut reader, .. }) = self.approvals.exact.remove(&key) else {
            return Task::none();
        };
        let diff = matches!(reader, Reader::Diff(..));
        let step = match status {
            IntentStatus::Completed(reply) => reader.push(reply),
            _ => None,
        };
        let (next, task) = match step {
            Some(BlobTextStep::Done(text)) => {
                (Exact::Parsing { diff }, self.exact_parse(key, reader, text))
            }
            Some(step) => (
                self.exact_step(reader, step).unwrap_or(Exact::Failed),
                Task::none(),
            ),
            None => (Exact::Failed, Task::none()),
        };
        let next = match next {
            Exact::Failed if diff => self.exact_fallback(key),
            next => next,
        };
        self.approvals.exact.insert(key, next);
        task
    }

    fn exact_parse(&self, key: Key, reader: Reader, text: String) -> Task<Message> {
        let Some(tool) = self.approval_call(key).map(|call| call.tool.clone()) else {
            return Task::none();
        };
        Task::perform(
            async move {
                let parse = move || match reader {
                    Reader::Diff(_, summary) => ExactArgs::proposed(&summary, &text),
                    Reader::Args(_) => Some(ExactArgs::new(&tool, &text)),
                };
                let parsed = tokio::task::spawn_blocking(parse).await.ok().flatten();
                parsed.map(Arc::new)
            },
            move |parsed| Message::Approval(ApprovalMsg::ExactParsed(key, parsed)),
        )
    }

    /// Keeps what was parsed while its card still waits for it.
    pub(super) fn exact_parsed(&mut self, key: Key, parsed: Option<Arc<ExactArgs>>) {
        let Some(Exact::Parsing { diff }) = self.approvals.exact.get(&key) else {
            return;
        };
        let exact = match parsed {
            Some(parsed) => Exact::Ready(parsed),
            None if *diff => self.exact_fallback(key),
            None => Exact::Failed,
        };
        self.approvals.exact.insert(key, exact);
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn a_huge_write_is_cut_and_stays_copyable() {
        let content = "line\\n".repeat(MAX_ROWS + 50);
        let whole = format!(r#"{{"path":"a.txt","content":"{content}"}}"#);
        let exact = ExactArgs::new("write", &whole);
        assert_eq!(exact.subject, "a.txt");
        assert_eq!(exact.change.len(), MAX_ROWS);
        assert!(exact.hidden >= 50);
        assert_eq!(&*exact.whole, whole);
    }

    #[test]
    fn a_write_too_large_to_compare_shows_its_text_and_not_the_json() {
        let content = "a longer line\\n".repeat(MAX_DIFF_BYTES / 8);
        let exact = ExactArgs::new(
            "write",
            &format!(r#"{{"path":"a.txt","content":"{content}"}}"#),
        );
        assert_eq!(exact.subject, "a.txt");
        assert!(exact.change.is_empty());
        assert!(exact.text.starts_with("a longer line\na longer line"));
        assert_eq!(exact.text.lines().count(), MAX_ROWS);
        assert_eq!(exact.hidden, MAX_DIFF_BYTES / 8 - MAX_ROWS);
        let emptied = ExactArgs::new("write", r#"{"path":"a.txt","content":""}"#);
        assert_eq!((&*emptied.text, &*emptied.whole), ("", ""));
    }

    #[test]
    fn a_long_command_shows_as_text_and_a_short_one_as_the_subject() {
        let long = ExactArgs::new("run_command", r#"{"command":"cat <<E\na\nE"}"#);
        assert_eq!((long.subject.as_str(), &*long.text), ("", "cat <<E\na\nE"));
        let short = ExactArgs::new("run_command", r#"{"command":"ls -l"}"#);
        assert_eq!((short.subject.as_str(), &*short.text), ("ls -l", ""));
        assert_eq!(short.folder, None);
        let below = ExactArgs::new("run_command", r#"{"cwd":"a/b","command":"ls"}"#);
        assert_eq!(below.folder.as_deref(), Some("in a/b"));
    }

    #[test]
    fn unreadable_arguments_show_as_they_are() {
        let exact = ExactArgs::new("run_command", "not json");
        assert_eq!(&*exact.text, "not json");
    }
}
