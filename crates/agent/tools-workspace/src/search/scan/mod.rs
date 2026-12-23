//! Matching the lines of the walked files within the match, size and time bounds.
use crate::prelude::*;

use agent::{FieldValue, MAX_RESULT_LIST_ITEMS, Records};
use folder::{Listing, ReadWindow, WorkspaceHandle};
use regex::{Regex, RegexBuilder};

use super::{COUNT, MATCH, MAX_MATCHES};
use crate::{
    bounded::Stop,
    report::{int, push},
    shape::MAX_LIST_BYTES,
    walk::{WALK_CUT, files},
};

/// Longest accepted pattern, in bytes.
const MAX_PATTERN_BYTES: usize = 1024;
/// Compiled regex size bound.
const MAX_REGEX_BYTES: usize = 1024 * 1024;
/// Larger files are skipped.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// A script gets this many bytes of a matched line.
const MAX_LINE_BYTES: usize = 1000;
/// The text for people has this many.
const MAX_SHOWN_BYTES: usize = 240;

/// What to keep of the matches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Keep {
    /// The text of at most this many matching lines.
    Lines(usize),
    /// Only how many there are.
    Count,
}

pub(super) struct Found {
    /// One line of text per match, for people.
    pub(super) lines: Vec<String>,
    pub(super) matches: Records,
    /// Matching lines per file; those kept, or all with [`Keep::Count`].
    pub(super) counts: Records,
    pub(super) counted: u64,
    files: usize,
    pub(super) skipped: usize,
    /// Matches whose text a script does not get whole.
    pub(super) cut_lines: u64,
    /// Files had matches that are in `counted` but not in `counts`.
    pub(super) uncounted_files: bool,
    bytes: usize,
    /// The match limit, once it left a match out.
    match_bound: Option<usize>,
    size_bound: bool,
    walk_bound: bool,
    stopped: bool,
}

impl Found {
    fn new(walk_bound: bool) -> Self {
        Self {
            lines: Vec::new(),
            matches: MATCH.list(),
            counts: COUNT.list(),
            counted: 0,
            files: 0,
            skipped: 0,
            cut_lines: 0,
            uncounted_files: false,
            bytes: 0,
            match_bound: None,
            size_bound: false,
            walk_bound,
            stopped: false,
        }
    }

    /// The limit that left matches out, if any; a cut walk first, as then only `path` helps.
    pub(super) const fn reason(&self) -> Option<&'static str> {
        if self.walk_bound {
            Some("walk_limit")
        } else if self.match_bound.is_some() {
            Some("match_limit")
        } else if self.size_bound {
            Some("size_limit")
        } else if self.stopped {
            Some("stopped")
        } else {
            None
        }
    }

    /// All matching lines there are; `None` when some were never seen.
    pub(super) const fn total(&self) -> Option<u64> {
        if self.reason().is_none() {
            Some(self.counted)
        } else {
            None
        }
    }

    /// How the next search gets the matches this one left out.
    fn advice(&self) -> &'static str {
        if self.walk_bound || self.stopped {
            // `path_glob` applies after the walk.
            "set path to a subfolder"
        } else if self.match_bound.is_some_and(|limit| limit < MAX_MATCHES) {
            "raise max_matches or make pattern, path_glob or path more specific"
        } else {
            "make pattern, path_glob or path more specific"
        }
    }

    pub(super) fn header(&self) -> String {
        let mut header = format!("{} matches in {} files", self.counted, self.files);
        if let Some(limit) = self.match_bound {
            header.push_str(&format!(
                "; truncated at the {limit}-match limit, more matches exist"
            ));
        }
        if self.size_bound {
            header.push_str("; truncated at the size limit of a result, more matches exist");
        }
        if self.walk_bound {
            header.push_str(&format!("; {WALK_CUT}, later files were not searched"));
        }
        if self.stopped {
            header.push_str("; truncated: stopped early by the deadline or a stop");
        }
        if self.reason().is_some() {
            header.push_str(&format!("; to continue, {}", self.advice()));
        }
        if self.skipped > 0 {
            header.push_str(&format!("; skipped {} large or binary files", self.skipped));
        }
        header
    }

    /// Whether `bytes` more fit the lists; takes them if so.
    const fn take(&mut self, bytes: usize) -> bool {
        let fits = self.bytes + bytes <= MAX_LIST_BYTES;
        if fits {
            self.bytes += bytes;
        }
        fits
    }

    /// Keeps one matching line, unless a limit is reached; false ends the scan.
    fn keep(&mut self, limit: usize, path: &str, line: usize, text: &str) -> Result<bool, Error> {
        if self.matches.len() >= limit {
            self.match_bound = Some(limit);
            return Ok(false);
        }
        let kept = cut(text, MAX_LINE_BYTES);
        let row = vec![
            FieldValue::Text(path.to_owned()),
            int(line as u64),
            FieldValue::Text(kept.to_owned()),
        ];
        if !self.take(row.iter().map(FieldValue::bytes).sum()) {
            self.size_bound = true;
            return Ok(false);
        }
        push(&mut self.matches, row)?;
        self.cut_lines += u64::from(kept.len() < text.len());
        self.lines
            .push(format!("{path}:{line}: {}", cut(text, MAX_SHOWN_BYTES)));
        Ok(true)
    }
}

pub(super) fn compile(pattern: &str, literal: bool) -> Result<Regex, Error> {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN_BYTES {
        return Err(tools_workspace_err!(
            InvalidArguments,
            "pattern must be 1 to 1024 bytes"
        ));
    }
    let source = if literal {
        regex::escape(pattern)
    } else {
        pattern.to_owned()
    };
    RegexBuilder::new(&source)
        .size_limit(MAX_REGEX_BYTES)
        .build()
        .map_err(|error| {
            let message = format!("invalid pattern: {error}");
            tools_workspace_err!(InvalidArguments, message, error)
        })
}

pub(super) fn scan(
    workspace: &dyn WorkspaceHandle,
    listing: &Listing,
    matcher: &Regex,
    path_glob: Option<&str>,
    keep: Keep,
    stop: &Stop,
) -> Result<Found, Error> {
    let max_bytes = MAX_FILE_BYTES.min(workspace.limits().max_read_bytes());
    let mut found = Found::new(listing.is_truncated());
    for (entry, path) in files(listing, path_glob) {
        if stop.reached() {
            found.stopped = true;
            break;
        }
        if entry.size() > max_bytes {
            found.skipped += 1;
            continue;
        }
        let read = match workspace.read(entry.path(), ReadWindow::head(max_bytes)) {
            Ok(read) => read,
            // Changed or removed since the walk; skip it.
            Err(_) => {
                found.skipped += 1;
                continue;
            }
        };
        if read.bytes().contains(&0) || read.is_truncated() {
            found.skipped += 1;
            continue;
        }
        let contents = String::from_utf8_lossy(read.bytes());
        // A file's count takes room before its matches do, so a kept match is always counted.
        let count_bytes = FieldValue::Int(0).bytes() + path.len();
        let (mut count, mut full) = (0, false);
        let mut counted = true;
        for (index, line) in contents.lines().enumerate() {
            if !matcher.is_match(line) {
                continue;
            }
            if count == 0 {
                counted = found.counts.len() < MAX_RESULT_LIST_ITEMS && found.take(count_bytes);
            }
            if let Keep::Lines(limit) = keep {
                // At the match limit that is the reason, also when the counts are full.
                if counted || found.matches.len() >= limit {
                    full = !found.keep(limit, &path, index + 1, line)?;
                } else {
                    found.size_bound = true;
                    full = true;
                }
                if full {
                    break;
                }
            }
            count += 1;
        }
        if count > 0 {
            found.files += 1;
            found.counted += count;
            if counted {
                push(&mut found.counts, vec![FieldValue::Text(path), int(count)])?;
            } else {
                found.uncounted_files = true;
            }
        }
        if full {
            break;
        }
    }
    Ok(found)
}

/// The start of `line`, at most `limit` bytes.
fn cut(line: &str, limit: usize) -> &str {
    line.get(..line.floor_char_boundary(limit)).unwrap_or(line)
}
