//! Command palette: entries, fuzzy search, grouping and row geometry.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cmp::Reverse;

use client_state::re_exports::SessionId;
use client_state::view::{Q, SessionStatus};

use crate::dock::{Dir, Pane};
use crate::icons::Icon;
use crate::layouts::Which;

pub(crate) use entries::pane_icon;
pub(crate) use fuzzy::fuzzy;
pub(crate) use state::{PaletteMsg, PaletteState};
pub(crate) use view::{hint, view};

mod entries;
mod fuzzy;
mod state;
mod view;

/// Input widget id.
pub(crate) const INPUT_ID: &str = "palette-input";
/// List scrollable id.
pub(crate) const LIST_ID: &str = "palette-list";

pub(crate) const ROW_H: f32 = 34.0;
pub(crate) const HEADER_H: f32 = 30.0;
pub(crate) const LIST_PAD: f32 = 6.0;
pub(crate) const MAX_LIST: f32 = 372.0;
/// Recently used commands shown for an empty query.
pub(crate) const MAX_RECENT: usize = 4;

/// Entry groups, in display order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum Section {
    Recent,
    Setup,
    Sessions,
    Panes,
    Layout,
    Appearance,
}

impl Section {
    /// Header text.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Recent => "RECENT",
            Self::Setup => "SETUP",
            Self::Sessions => "SESSIONS",
            Self::Panes => "PANES",
            Self::Layout => "LAYOUT",
            Self::Appearance => "APPEARANCE",
        }
    }
}

/// What an entry does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cmd {
    Session(Q<SessionId>),
    TogglePane(Pane),
    FocusPane(Pane),
    MovePane(Dir),
    ResetLayout,
    ApplyLayout(Which),
    SaveLayout,
    DeleteLayout(usize),
    ToggleTheme,
    ToggleSidebar,
    Settings,
    Profiles,
    /// The Setup checklist.
    Setup,
    /// Connect another master.
    AddMaster,
    ProjectWizard,
    SessionWizard,
    SessionSettings(Q<SessionId>),
    ConnectDevice,
}

/// Leading glyph of an entry.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Lead {
    Icon(Icon),
    Dot(SessionStatus),
}

/// One runnable entry.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) cmd: Cmd,
    pub(crate) section: Section,
    pub(crate) lead: Lead,
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) hint: &'static str,
}

/// An entry matching the query.
#[derive(Debug, PartialEq)]
pub(crate) struct Hit {
    pub(crate) entry: usize,
    pub(crate) section: Section,
    /// Char indices of the title that matched the query.
    pub(crate) indices: Vec<usize>,
}

/// Filters and groups entries into sections. Sections are ordered by their best match;
/// with an empty query, recently used commands come first.
pub(crate) fn search(entries: &[Entry], query: &str, recent: &[Cmd]) -> Vec<Hit> {
    if query.trim().is_empty() {
        let mut hits: Vec<Hit> = vec![];
        for c in recent.iter().take(MAX_RECENT) {
            if let Some(entry) = entries.iter().position(|e| e.cmd == *c) {
                hits.push(Hit {
                    entry,
                    section: Section::Recent,
                    indices: vec![],
                });
            }
        }
        let mut rest: Vec<Hit> = entries
            .iter()
            .enumerate()
            .filter(|(i, _)| !hits.iter().any(|h| h.entry == *i))
            .map(|(entry, e)| Hit {
                entry,
                section: e.section,
                indices: vec![],
            })
            .collect();
        rest.sort_by_key(|h| h.section);
        hits.extend(rest);
        return hits;
    }
    let mut scored: Vec<(i32, Hit)> = entries
        .iter()
        .enumerate()
        .filter_map(|(entry, e)| {
            let (s, indices) = fuzzy(query, &e.title)?;
            Some((
                s,
                Hit {
                    entry,
                    section: e.section,
                    indices,
                },
            ))
        })
        .collect();
    let best = |s: Section| {
        scored
            .iter()
            .filter(|(_, h)| h.section == s)
            .map(|(s, _)| *s)
            .max()
            .unwrap_or(i32::MIN)
    };
    let mut keys: Vec<(Section, i32)> = vec![];
    for (_, h) in &scored {
        if !keys.iter().any(|(s, _)| *s == h.section) {
            keys.push((h.section, best(h.section)));
        }
    }
    keys.sort_by_key(|&(s, b)| (Reverse(b), s));
    scored.sort_by_key(|(s, h)| (keys.iter().position(|(k, _)| *k == h.section), Reverse(*s)));
    scored.into_iter().map(|(_, h)| h).collect()
}

/// A list row: a section header or a hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RowKind {
    Header(Section),
    /// Index into the hit list.
    Item(usize),
}

/// A placed list row.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Row {
    pub(crate) kind: RowKind,
    pub(crate) y: f32,
    pub(crate) h: f32,
}

/// Lays hits out as section headers and fixed-height rows; returns the rows and content height.
pub(crate) fn rows(hits: &[Hit]) -> (Vec<Row>, f32) {
    let mut out = vec![];
    let mut y = LIST_PAD;
    let mut last = None;
    for (i, h) in hits.iter().enumerate() {
        if last != Some(h.section) {
            out.push(Row {
                kind: RowKind::Header(h.section),
                y,
                h: HEADER_H,
            });
            y += HEADER_H;
            last = Some(h.section);
        }
        out.push(Row {
            kind: RowKind::Item(i),
            y,
            h: ROW_H,
        });
        y += ROW_H;
    }
    (out, y + LIST_PAD)
}

/// Top, bottom and row y of hit `sel`, extended over its section header when it is first.
pub(crate) fn span_of(rows: &[Row], sel: usize) -> Option<(f32, f32, f32)> {
    let at = rows.iter().position(|r| r.kind == RowKind::Item(sel))?;
    let r = rows.get(at)?;
    let prev = at.checked_sub(1).and_then(|p| rows.get(p));
    let top = match prev {
        Some(prev) if matches!(prev.kind, RowKind::Header(_)) => {
            if at == 1 {
                0.0
            } else {
                prev.y
            }
        }
        Some(_) | None => r.y,
    };
    Some((top, r.y + r.h, r.y))
}

/// Scroll offset that brings `[top, bottom]` into a viewport of height `view`.
pub(crate) fn reveal(offset: f32, view: f32, top: f32, bottom: f32) -> f32 {
    if top < offset {
        top
    } else if bottom > offset + view {
        bottom - view
    } else {
        offset
    }
}

/// `sel` moved by `delta`, wrapping within `len`.
pub(crate) fn step(sel: usize, delta: i32, len: usize) -> usize {
    let (Ok(sel), Ok(len)) = (i64::try_from(sel), i64::try_from(len)) else {
        return 0;
    };
    if len == 0 {
        return 0;
    }
    usize::try_from((sel + i64::from(delta)).rem_euclid(len)).unwrap_or(0)
}
