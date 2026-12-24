//! `/files` and `/more`: a scratch folder or file, printed part by part.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_present::re_exports::UtcOffset;
use client_present::{
    ScratchOpen, ScratchShown, ScratchStep, scratch_binary, scratch_empty, scratch_empty_file,
    scratch_listed, scratch_shown, scratch_text, visible_name, visible_text,
};
use client_state::re_exports::{SessionId, Timestamp};
use client_state::view::{IntentFailure, IntentId, IntentStatus, Q, ScratchContents, ScratchKind};

use crate::output;

/// Bytes of a file printed at a time.
pub(crate) const PART: u64 = 16 * 1024;
/// Entries of a folder printed at a time.
const ENTRIES: u16 = 100;
/// Prints the next part.
const MORE: &str = "Type /more to go on.";

/// What was printed of the opened path.
#[derive(Debug)]
pub(crate) struct Files {
    open: ScratchOpen,
    /// The read in flight.
    reading: Option<IntentId>,
    /// Entries printed.
    entries: usize,
    /// The bytes printed, to tell whether a file changed between two parts.
    printed: Vec<u8>,
}

impl Files {
    pub(crate) fn new(session: Q<SessionId>, path: &str, chunk: u32) -> Self {
        let path = path.trim_end_matches('/').to_owned();
        Self {
            open: ScratchOpen::new(session, path, ScratchKind::Folder, chunk, PART).page(ENTRIES),
            reading: None,
            entries: 0,
            printed: Vec::new(),
        }
    }

    pub(crate) fn start(&mut self) -> ScratchStep {
        self.open.start()
    }

    /// The file that was read.
    #[cfg(test)]
    pub(crate) fn contents(&self) -> Option<std::sync::Arc<ScratchContents>> {
        match self.open.shown() {
            Some(ScratchShown::File(contents)) => Some(std::sync::Arc::clone(contents)),
            _ => None,
        }
    }

    pub(crate) const fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Reads the next part; `None` when everything was printed.
    pub(crate) fn more(&mut self) -> Option<ScratchStep> {
        let rest = match self.open.shown() {
            Some(ScratchShown::Folder(folder)) => folder.has_more(),
            Some(ScratchShown::File(contents)) => {
                contents.is_cut() && scratch_text(contents).is_some()
            }
            // Nothing arrived yet, so this tries again.
            None => true,
        };
        rest.then(|| self.open.more(PART))
    }

    pub(crate) const fn sent(&mut self, id: IntentId) {
        self.reading = Some(id);
    }

    /// Drops a read that could not be sent.
    pub(crate) fn unsent(&mut self) {
        self.reading = None;
        self.open.cancel();
    }

    /// Takes what became of a read; `None` when it is another's or still runs.
    pub(crate) fn settle(&mut self, id: IntentId, status: &IntentStatus) -> Option<ScratchStep> {
        if self.reading != Some(id) {
            return None;
        }
        let step = self.open.settle(status)?;
        self.reading = None;
        Some(step)
    }

    /// Ends a read whose answer may be among missed events.
    pub(crate) fn missed(&mut self) -> Option<ScratchStep> {
        self.reading
            .take()
            .map(|_| self.open.failed(IntentFailure::ConnectionLost))
    }

    /// The part that arrived, as lines to print.
    pub(crate) fn lines(&mut self, now: Timestamp, offset: UtcOffset) -> Vec<String> {
        match self.open.shown() {
            Some(ScratchShown::Folder(folder)) => {
                let mut lines = Vec::new();
                if self.entries == 0 {
                    lines.push(self.heading());
                }
                let entries = folder.entries();
                let new = entries.get(self.entries..).unwrap_or_default();
                lines.extend(output::scratch_lines(new, now, offset));
                if entries.is_empty() {
                    lines.push(scratch_empty(self.open.path()).to_owned());
                }
                lines.extend(scratch_listed(folder).map(|listed| format!("{listed}. {MORE}")));
                self.entries = entries.len();
                lines
            }
            Some(ScratchShown::File(contents)) => {
                let contents = std::sync::Arc::clone(contents);
                self.file_lines(&contents)
            }
            None => Vec::new(),
        }
    }

    fn file_lines(&mut self, contents: &ScratchContents) -> Vec<String> {
        let Some(text) = scratch_text(contents) else {
            return vec![self.heading(), scratch_binary(contents.total_size())];
        };
        let mut lines = Vec::new();
        if !contents.data().starts_with(&self.printed) {
            lines.push(String::from(
                "The file has changed, so it is printed from its start again.",
            ));
            self.printed.clear();
        }
        if self.printed.is_empty() {
            lines.push(self.heading());
        }
        let rest = text.get(self.printed.len()..).unwrap_or_default();
        // A line cut in two would look like two lines.
        let end = match rest.rfind('\n') {
            Some(end) if contents.is_cut() => end + 1,
            _ => rest.len(),
        };
        let part = rest.get(..end).unwrap_or_default();
        self.printed.extend_from_slice(part.as_bytes());
        if text.is_empty() {
            lines.push(scratch_empty_file().to_owned());
        } else if !part.is_empty() {
            let part = part.replace("\r\n", "\n");
            lines.push(visible_text(part.strip_suffix('\n').unwrap_or(&part)).into_owned());
        }
        lines.extend(scratch_shown(contents).map(|shown| format!("{shown}. {MORE}")));
        lines
    }

    /// The path as it can be typed again.
    fn heading(&self) -> String {
        let path = self.open.path();
        if path.is_empty() {
            return format!("{}:", client_present::scratch_title());
        }
        let end = if self.open.is_folder() { "/" } else { "" };
        format!("{}{end}:", visible_name(path))
    }

    /// What to say about a failed read.
    pub(crate) fn failure(&self, failure: &IntentFailure) -> String {
        let wording = client_present::scratch_failure(failure, self.open.is_folder(), None);
        let text = crate::error::sentences(&wording);
        let again = if self.open.shown().is_some() {
            String::from("Type /more to try again.")
        } else if self.open.path().is_empty() {
            String::from("Type /files to try again.")
        } else {
            format!(
                "Type /files {} to try again.",
                visible_name(self.open.path())
            )
        };
        format!("{text} {again}")
    }
}
