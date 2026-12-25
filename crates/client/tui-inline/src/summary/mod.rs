//! What a summary leaves in scrollback.
use crate::prelude::*;

use client_present::{root_marker, run_marker};
use client_state::view::{RootStanding, SessionView, SummaryMark};

use crate::text::{prefixed_rows, wrap_rows};

/// Prefix of the rows under the title.
const UNDER: (&str, &str) = ("  ", "  ");

/// The marker, and for a root what reads it and takes it back.
pub(crate) fn mark_rows(view: &SessionView, mark: &SummaryMark<'_>, width: WrapWidth) -> Vec<Row> {
    let marker = match mark {
        SummaryMark::Run(run) => run_marker(view, run),
        SummaryMark::Root(root) => root_marker(view, root),
    };
    let mut rows = wrap_rows(&format!("─ {}", marker.title), width, RowStyle::Accent);
    let lines = marker.lines.iter().map(String::as_str);
    let hint = match mark {
        SummaryMark::Run(_) => None,
        SummaryMark::Root(root) => hint(view, view.root_standing(root.id), width),
    };
    for line in lines.chain(hint.as_deref()) {
        rows.extend(prefixed_rows(line, width, RowStyle::Dim, UNDER));
    }
    rows
}

fn hint(view: &SessionView, standing: Option<RootStanding>, width: WrapWidth) -> Option<String> {
    // Plain output has no slash commands.
    let plain = width == WrapWidth::Unbounded;
    let session = view.session.id();
    match standing? {
        RootStanding::InUse if plain => Some(format!(
            "`hn-code sessions summary {session}` prints it, `hn-code sessions undo-summary {session}` undoes it."
        )),
        RootStanding::InUse => Some(String::from("/summary prints it, /summary undo undoes it.")),
        RootStanding::Undone if plain => Some(format!(
            "`hn-code sessions redo-summary {session}` uses it again."
        )),
        RootStanding::Undone => Some(String::from("/summary redo uses it again.")),
        RootStanding::Replaced => None,
    }
}
