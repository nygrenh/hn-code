//! `diff-tree -z` output: the status list joined with the line counts.
use crate::prelude::*;

use std::collections::HashMap;

use folder::{ChangeKind, ChangedFile};

pub(super) fn changed_files(status: &[u8], counts: &[u8]) -> Result<Vec<ChangedFile>, Error> {
    let mut lines = HashMap::new();
    for record in records(counts) {
        let mut fields = record.splitn(3, |byte| *byte == b'\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err(malformed());
        };
        lines.insert(path, (number(added), number(removed)));
    }
    let mut fields = records(status);
    let mut files = Vec::new();
    while let Some(code) = fields.next() {
        let path = fields.next().ok_or_else(malformed)?;
        let change = match code {
            b"A" => ChangeKind::Added,
            b"D" => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };
        let (insertions, deletions) = lines.get(path).copied().unwrap_or_default();
        files.push(ChangedFile {
            path: String::from_utf8_lossy(path).into_owned(),
            change,
            insertions,
            deletions,
        });
    }
    Ok(files)
}

fn records(output: &[u8]) -> impl Iterator<Item = &[u8]> {
    output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
}

/// A line count; `-` marks a binary file.
fn number(field: &[u8]) -> u32 {
    std::str::from_utf8(field)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0)
}

fn malformed() -> Error {
    folder_git_err!(Git, "git diff output is malformed")
}
