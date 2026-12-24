//! Scratch folders and files as lines and as JSON, never with raw control characters.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_present::re_exports::UtcOffset;
use client_present::{scratch_facts, scratch_name, scratch_text, when};
use client_state::re_exports::Timestamp;
use client_state::view::{ScratchContents, ScratchEntryView, ScratchKind, ScratchName};
use serde_json::{Value, json};

/// Names line up until this many characters.
const NAME_COLUMN: usize = 40;

/// One line per entry: its name, then what it is. Folders end in `/`.
pub(crate) fn scratch_lines(
    entries: &[ScratchEntryView],
    now: Timestamp,
    offset: UtcOffset,
) -> Vec<String> {
    let names: Vec<_> = entries.iter().map(name).collect();
    let widths = names.iter().map(|name| name.chars().count());
    let width = widths.max().unwrap_or(0).min(NAME_COLUMN);
    let lines = entries.iter().zip(names).map(|(entry, name)| {
        let facts = scratch_facts(entry, |at| when(now, at, offset));
        format!("{name:<width$}  {facts}")
    });
    lines.collect()
}

fn name(entry: &ScratchEntryView) -> String {
    let end = if entry.kind == ScratchKind::Folder {
        "/"
    } else {
        ""
    };
    format!("{}{end}", scratch_name(&entry.name))
}

/// One entry; `path` is `null` when no request can name it.
pub(crate) fn scratch_entry(folder: &str, entry: &ScratchEntryView) -> Value {
    json!({
        "name": entry.name.as_str(),
        "path": entry.name.path_in(folder),
        "exact_name": matches!(entry.name, ScratchName::Exact(_)),
        "kind": entry.kind.wire_name(),
        "link": entry.is_link,
        "size": (entry.kind == ScratchKind::File).then_some(entry.size),
        "modified_at": entry.modified.map(|at| at.to_string()),
    })
}

/// A whole file; `text` is `null` when it is not text.
pub(crate) fn scratch_file(path: &str, contents: &ScratchContents) -> Value {
    json!({
        "path": path,
        "size": contents.total_size(),
        "text": scratch_text(contents),
    })
}

/// `value` as one line in which every hidden character is escaped, still the same JSON.
pub(crate) fn plain_json(value: &Value) -> String {
    let mut line = String::new();
    for ch in value.to_string().chars() {
        // Outside strings JSON holds no such character.
        if ch.is_control() || client_present::hidden(ch) {
            line.push_str(&format!("\\u{:04x}", u32::from(ch)));
        } else {
            line.push(ch);
        }
    }
    line
}
