//! Wording for a session's scratch files, and the state of browsing them.
use crate::prelude::*;

use std::borrow::Cow;

use client_state::re_exports::{MasterId, TurnId};
use client_state::view::{
    IntentFailure, RpcFailureDetail, ScratchContents, ScratchEntryView, ScratchKind, ScratchName,
    ScratchProblem, SessionView, ToolCallState, TranscriptEntry,
};
use time_base::Timestamp;

use crate::bytes;

pub use open::{ScratchFolder, ScratchOpen, ScratchShown, ScratchStep};
pub use paths::scratch_paths;

mod open;
mod paths;

/// Names the place everywhere.
pub const fn scratch_title() -> &'static str {
    "Scratch files"
}

/// What the files are, where they are first met.
pub const fn scratch_about() -> &'static str {
    "Temporary files that the model's scripts keep for this session"
}

/// While a folder or file is read for the first time.
pub const fn scratch_reading() -> &'static str {
    "Reading…"
}

/// A folder without entries; `path` is empty for the scratch folder itself.
pub const fn scratch_empty(path: &str) -> &'static str {
    if path.is_empty() {
        "No scratch files yet"
    } else {
        "This folder is empty"
    }
}

/// Beside a file that a plan mentions.
pub const fn scratch_beside_plan() -> &'static str {
    "This is the current file. It may change, but the text of the plan does not."
}

/// Beside the buttons that open files a plan names.
pub const fn scratch_in_plan() -> &'static str {
    "This plan names scratch files. They may have changed since it was written."
}

/// How much of a folder is listed; `None` when that is all of it.
pub fn scratch_listed(folder: &ScratchFolder) -> Option<String> {
    folder.has_more().then(|| {
        let count = u64::try_from(folder.entries().len()).unwrap_or(u64::MAX);
        let entries = crate::plural(count, "entry", "entries");
        format!("Showing the first {entries}")
    })
}

/// How much of a file is shown; `None` when that is all of it.
pub fn scratch_shown(contents: &ScratchContents) -> Option<String> {
    let held = u64::try_from(contents.data().len()).unwrap_or(u64::MAX);
    contents.is_cut().then(|| {
        format!(
            "Showing the first {} of {}",
            bytes(held),
            bytes(contents.total_size())
        )
    })
}

/// A file that is not text.
pub fn scratch_binary(size: u64) -> String {
    format!("This file is not text. Its size is {}.", bytes(size))
}

/// A file without a byte.
pub const fn scratch_empty_file() -> &'static str {
    "This file is empty"
}

/// The text of a file; `None` when it is not text.
pub fn scratch_text(contents: &ScratchContents) -> Option<&str> {
    contents.text().filter(|text| !text.contains('\0'))
}

/// An entry's name with everything invisible or misleading written out.
pub fn scratch_name(name: &ScratchName) -> Cow<'_, str> {
    visible_name(name.as_str())
}

/// A name or path with everything invisible or misleading written out.
pub fn visible_name(name: &str) -> Cow<'_, str> {
    escaped(name, |ch| ch.is_control() || misleading(ch))
}

/// Text with control characters written out, except line breaks and tabs.
pub fn visible_text(text: &str) -> Cow<'_, str> {
    escaped(text, hidden)
}

/// Whether `ch` of a text has to be written out to be seen.
pub fn hidden(ch: char) -> bool {
    (ch.is_control() && !matches!(ch, '\n' | '\t'))
        || matches!(ch, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Characters that reorder or hide parts of a name.
fn misleading(ch: char) -> bool {
    hidden(ch)
        || matches!(
            ch,
            '\u{200b}'..='\u{200d}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
        )
}

fn escaped(text: &str, hidden: impl Fn(char) -> bool) -> Cow<'_, str> {
    if !text.chars().any(&hidden) {
        return Cow::Borrowed(text);
    }
    let mut shown = String::with_capacity(text.len());
    for ch in text.chars() {
        if hidden(ch) {
            shown.extend(ch.escape_default());
        } else {
            shown.push(ch);
        }
    }
    Cow::Owned(shown)
}

/// Kind, size and time of an entry, `12.0 KiB, 3 minutes ago`, or why it cannot be opened.
pub fn scratch_facts(entry: &ScratchEntryView, when: impl Fn(Timestamp) -> String) -> String {
    if let Some(closed) = scratch_closed(entry) {
        return closed.to_owned();
    }
    let link = if entry.is_link { "link, " } else { "" };
    let kind = match entry.kind {
        ScratchKind::File => bytes(entry.size),
        ScratchKind::Folder => String::from("folder"),
        ScratchKind::Link | ScratchKind::Other | ScratchKind::Unknown(_) => String::new(),
    };
    let when = entry
        .modified
        .map_or_else(String::new, |at| format!(", {}", when(at)));
    format!("{link}{kind}{when}")
}

/// Why `entry` cannot be opened; `None` when it can.
pub fn scratch_closed(entry: &ScratchEntryView) -> Option<&'static str> {
    match (&entry.name, entry.kind) {
        (ScratchName::Unusable(_), _) => Some("This name cannot be opened"),
        (ScratchName::Exact(_), ScratchKind::File | ScratchKind::Folder) => None,
        (ScratchName::Exact(_), ScratchKind::Link) => Some("This link cannot be followed"),
        (ScratchName::Exact(_), ScratchKind::Other | ScratchKind::Unknown(_)) => {
            Some("This is not a regular file")
        }
    }
}

/// Why a folder or file could not be read.
pub fn scratch_failure(failure: &IntentFailure, folder: bool, master: Option<MasterId>) -> Wording {
    let wording = crate::failure(failure, master);
    let rpc = match failure {
        IntentFailure::Rejected(rpc) => rpc,
        // The general wording is about changes that wait to be sent.
        IntentFailure::NotConnected | IntentFailure::ConnectionLost => {
            return wording.with_detail("Reconnect, then try again.");
        }
        _ => return wording,
    };
    match rpc.detail {
        RpcFailureDetail::Scratch(ScratchProblem::Missing) if folder => {
            Wording::label("The folder no longer exists")
        }
        RpcFailureDetail::Scratch(ScratchProblem::Changed) => {
            wording.with_detail("Try again when the script is done.")
        }
        _ => wording,
    }
}

/// Changes when a script of the newest response ends, so that open files can be read again.
pub fn scripts_ended(view: &SessionView) -> Option<(TurnId, usize)> {
    let turn = view.turns.last()?;
    let ended = turn.entries.iter().filter(|entry| {
        matches!(entry, TranscriptEntry::Tool(call)
            if matches!(call.state, ToolCallState::Completed(_))
                && crate::tool_kind(&call.tool) == crate::ToolKind::Script)
    });
    Some((turn.id, ended.count()))
}
