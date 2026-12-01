//! Plain-language names the GUI shows for modes and sessions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{Mode, SessionRow};

use crate::connection::absolute;
use crate::model::Model;

/// How a mode is called everywhere, matching the CLI.
pub(crate) const fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "Answer questions",
        Mode::Plan => "Plan first",
        Mode::Agent => "Do the work",
        _ => "Another mode",
    }
}

/// A session's title, or "Untitled session".
fn base(s: &SessionRow) -> &str {
    if s.title.trim().is_empty() {
        "Untitled session"
    } else {
        s.title.as_str()
    }
}

/// A session's name for lists. When another session shares the title, the
/// project (if `with_project`) and the start time tell them apart.
pub(crate) fn session_label(model: &Model, s: &SessionRow, with_project: bool) -> String {
    let title = base(s);
    let twins: Vec<&SessionRow> = model
        .list
        .sessions
        .iter()
        .filter(|o| o.id != s.id && base(o) == title)
        .collect();
    if twins.is_empty() {
        return title.to_owned();
    }
    let project = with_project
        .then(|| model.project_of(s))
        .flatten()
        .map(|p| p.name.as_str());
    let started = format!("started {}", absolute(s.created_at));
    let unique = project.is_some_and(|name| {
        twins
            .iter()
            .all(|o| model.project_of(o).map(|p| p.name.as_str()) != Some(name))
    });
    match (project, unique) {
        (Some(name), true) => format!("{title} · {name}"),
        (Some(name), false) => format!("{title} · {name} · {started}"),
        (None, _) => format!("{title} · {started}"),
    }
}
