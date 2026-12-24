//! A plan's text parsed ahead: all of it, and the start a long one shows folded.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::view::PlanView;

use crate::ui::{Doc, parse_markdown};

/// What a folded plan shows at most, so the answers stay in reach below it.
const FOLDED_LINES: usize = 14;
const FOLDED_BYTES: usize = 900;

/// One parsed plan.
#[derive(Debug)]
pub(crate) struct PreparedPlan {
    pub(crate) doc: Doc,
    /// Its start, when the plan is long.
    pub(crate) start: Option<Doc>,
    /// Scratch files that it names.
    pub(crate) files: Vec<String>,
    /// Its non-ASCII characters.
    pub(super) unusual: HashSet<char>,
}

impl PreparedPlan {
    pub(crate) fn new(plan: &PlanView) -> Self {
        let text = plan.title.chars().chain(plan.body.chars());
        Self {
            doc: parse_markdown(&plan.body),
            start: start(&plan.body).map(|start| parse_markdown(&start)),
            files: client_present::scratch_paths(&plan.body),
            unusual: text.filter(|c| !c.is_ascii()).collect(),
        }
    }
}

/// The first lines of `body`; `None` when all of it is short enough to show.
pub(super) fn start(body: &str) -> Option<String> {
    let body = body.trim_end();
    let mut end = 0;
    let mut fence = None;
    for (count, line) in body.split_inclusive('\n').enumerate() {
        if count == FOLDED_LINES || end + line.len() > FOLDED_BYTES {
            let mut start = body.get(..end).unwrap_or_default().to_owned();
            if end == 0 {
                // One line is longer than the whole start.
                start = body
                    .get(..body.floor_char_boundary(FOLDED_BYTES))?
                    .to_owned();
                start.push('…');
            }
            if let Some(fence) = fence {
                start.push_str(fence);
            }
            return Some(start);
        }
        let mark = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|it| mark.starts_with(it));
        fence = match (fence, mark) {
            (None, mark) => mark,
            (Some(open), Some(mark)) if mark == open => None,
            (open, _) => open,
        };
        end += line.len();
    }
    None
}
