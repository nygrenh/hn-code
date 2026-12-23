//! Matching the lines of the walked files within the match, size and time bounds.
use crate::prelude::*;

use folder::{Listing, ReadWindow, WorkspaceHandle};
use regex::{Regex, RegexBuilder};

use super::NARROWING;
use crate::{
    bounded::Stop,
    walk::{WALK_CUT, files},
};

/// Longest accepted pattern, in bytes.
const MAX_PATTERN_BYTES: usize = 1024;
/// Compiled regex size bound.
const MAX_REGEX_BYTES: usize = 1024 * 1024;
/// Larger files are skipped.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Matched lines are cut to this many bytes.
const MAX_LINE_BYTES: usize = 240;

/// What to keep of the matches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Keep {
    /// The text of at most this many matching lines.
    Lines(usize),
    /// Only how many there are.
    Count,
}

impl Keep {
    pub(super) const fn limit(self) -> Option<usize> {
        match self {
            Self::Lines(limit) => Some(limit),
            Self::Count => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Found {
    pub(super) lines: Vec<String>,
    pub(super) matches: u64,
    pub(super) files: usize,
    pub(super) skipped: usize,
    /// The match limit, once it left a match out.
    match_bound: Option<usize>,
    walk_bound: bool,
    stopped: bool,
}

impl Found {
    /// The first limit that left matches out, if any.
    pub(super) const fn reason(&self) -> Option<&'static str> {
        if self.match_bound.is_some() {
            Some("match_limit")
        } else if self.walk_bound {
            Some("walk_limit")
        } else if self.stopped {
            Some("stopped")
        } else {
            None
        }
    }

    pub(super) fn header(&self) -> String {
        let mut header = format!("{} matches in {} files", self.matches, self.files);
        if let Some(limit) = self.match_bound {
            header.push_str(&format!(
                "; truncated at the {limit}-match limit, more matches exist"
            ));
        }
        if self.walk_bound {
            header.push_str(&format!("; {WALK_CUT}, later files were not searched"));
        }
        if self.stopped {
            header.push_str("; truncated: stopped early by the deadline or a stop");
        }
        if self.reason().is_some() {
            header.push_str(&format!("; to continue, {NARROWING}"));
        }
        if self.skipped > 0 {
            header.push_str(&format!("; skipped {} large or binary files", self.skipped));
        }
        header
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
) -> Found {
    let max_bytes = MAX_FILE_BYTES.min(workspace.limits().max_read_bytes());
    let mut found = Found {
        walk_bound: listing.is_truncated(),
        ..Found::default()
    };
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
        let before = found.matches;
        for (index, line) in contents.lines().enumerate() {
            if !matcher.is_match(line) {
                continue;
            }
            if let Keep::Lines(limit) = keep {
                if found.lines.len() == limit {
                    found.match_bound = Some(limit);
                    break;
                }
                found
                    .lines
                    .push(format!("{path}:{}: {}", index + 1, cut(line)));
            }
            found.matches += 1;
        }
        if found.matches > before {
            found.files += 1;
        }
        if found.match_bound.is_some() {
            break;
        }
    }
    found
}

fn cut(line: &str) -> &str {
    if line.len() <= MAX_LINE_BYTES {
        return line;
    }
    let mut end = MAX_LINE_BYTES;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line.get(..end).unwrap_or(line)
}
