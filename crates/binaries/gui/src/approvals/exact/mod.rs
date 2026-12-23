//! Exact arguments of the approvals on screen whose cards hold only a preview.
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{
    BlobTextStep, ContentView, Intent, IntentId, IntentReply, IntentStatus, ToolArgsOf,
    ToolArgsText, json_str_field,
};
use iced::Task;

use crate::app::{App, Message};
use crate::diff::{self, DiffLine};

use super::{ApprovalMsg, Key};

/// Lines laid out at most; the rest is offered as a copy.
pub(crate) const MAX_ROWS: usize = 400;
/// Characters kept of one shown line.
const MAX_COLUMNS: usize = 2_000;
/// Changes larger than this are shown as text, not compared.
const MAX_DIFF_BYTES: usize = 256 * 1024;

/// Verified arguments, cut to what a card lays out.
#[derive(Debug)]
pub(crate) struct ExactArgs {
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
    /// The complete arguments.
    pub(crate) whole: Arc<str>,
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(MAX_COLUMNS) {
        Some((end, _)) => format!("{}…", line.get(..end).unwrap_or_default()),
        None => line.to_owned(),
    }
}

impl ExactArgs {
    /// Parses and compares; may take long, so it runs off the UI thread.
    pub(crate) fn new(tool: &str, whole: &str) -> Self {
        let subject = client_present::args_subject(tool, whole);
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
        let run = client_present::tool_kind(tool) == client_present::ToolKind::Run;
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
            folder: client_present::args_folder(tool, whole),
            change,
            text: text.into(),
            hidden,
            whole: whole.into(),
        }
    }
}

/// How far reading one approval's arguments is.
#[derive(Debug)]
pub(crate) enum Exact {
    Reading {
        intent: IntentId,
        reader: Box<ToolArgsText>,
    },
    /// Read and verified; being parsed.
    Parsing,
    Ready(Arc<ExactArgs>),
    Failed,
}

impl App {
    /// Follows the cards and script pages on screen with their reads.
    pub(crate) fn approvals_sync(&mut self) {
        self.exact_sync();
        self.scripts_sync(std::time::Instant::now());
    }

    /// Reads the arguments of the first card on screen that lacks them; one at a time.
    pub(super) fn exact_sync(&mut self) {
        let Some(session) = self.active.filter(|_| self.sink.is_some()) else {
            return;
        };
        let shown = self.shown_approvals(session);
        // Answered and paged-away cards free their text.
        self.approvals.exact.retain(|key, _| shown.contains(key));
        let busy = |exact: &Exact| matches!(exact, Exact::Reading { .. });
        if self.approvals.exact.values().any(busy) {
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
            let Some(started) = self.exact_reader(key, chunk) else {
                continue;
            };
            let exact = started
                .and_then(|(reader, step)| self.exact_step(reader, step))
                .unwrap_or(Exact::Failed);
            let reading = busy(&exact);
            self.approvals.exact.insert(key, exact);
            if reading {
                return;
            }
        }
    }

    /// A reader for `key`; `None` when its card already has the exact arguments.
    fn exact_reader(
        &self,
        key: Key,
        chunk: u32,
    ) -> Option<Result<(Box<ToolArgsText>, BlobTextStep), Error>> {
        let call = self.approval_call(key)?;
        if !matches!(call.args, ContentView::Blob { .. }) {
            return None;
        }
        let approval = call.approval.as_ref()?;
        let start = || {
            let mut reader = ToolArgsText::new(
                key.0,
                ToolArgsOf::Approval(approval.id),
                approval.args_digest,
                approval.args_size,
                chunk,
            )?;
            let step = reader.start()?;
            Ok((Box::new(reader), step))
        };
        Some(start().map_err(|error: client_state::Error| {
            gui_err!(Runtime, "approval arguments cannot be read", error)
        }))
    }

    fn exact_step(&self, reader: Box<ToolArgsText>, step: BlobTextStep) -> Result<Exact, Error> {
        match step {
            BlobTextStep::Read(read) => {
                let sink = self
                    .sink
                    .as_ref()
                    .ok_or_else(|| gui_err!(Runtime, "not connected"))?;
                let intent = sink.submit(Intent::Read(read))?;
                Ok(Exact::Reading { intent, reader })
            }
            BlobTextStep::Done(_) => Ok(Exact::Parsing),
        }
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
        let step = match status {
            IntentStatus::Completed(IntentReply::ToolArgs(range)) => {
                reader.push(range.clone()).ok()
            }
            _ => None,
        };
        let (next, task) = match step {
            Some(BlobTextStep::Done(text)) => (Exact::Parsing, self.exact_parse(key, text)),
            Some(step) => (
                self.exact_step(reader, step).unwrap_or(Exact::Failed),
                Task::none(),
            ),
            None => (Exact::Failed, Task::none()),
        };
        self.approvals.exact.insert(key, next);
        task
    }

    fn exact_parse(&self, key: Key, text: String) -> Task<Message> {
        let Some(tool) = self.approval_call(key).map(|call| call.tool.clone()) else {
            return Task::none();
        };
        Task::perform(
            async move {
                let parse = move || Arc::new(ExactArgs::new(&tool, &text));
                tokio::task::spawn_blocking(parse).await.ok()
            },
            move |parsed| Message::Approval(ApprovalMsg::ExactParsed(key, parsed)),
        )
    }

    /// Keeps parsed arguments while their card still waits for them.
    pub(super) fn exact_parsed(&mut self, key: Key, parsed: Option<Arc<ExactArgs>>) {
        if let Some(exact @ Exact::Parsing) = self.approvals.exact.get_mut(&key) {
            *exact = parsed.map_or(Exact::Failed, Exact::Ready);
        }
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
