//! Plain-language names the GUI shows for modes and sessions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{Mode, SessionRow};

use crate::model::Model;

/// How a mode is called everywhere, matching the CLI.
pub(crate) fn mode_name(mode: Mode) -> String {
    client_present::mode(mode).headline.into_owned()
}

/// A label with enough context to distinguish sessions sharing a title.
pub(crate) fn session_label(model: &Model, session: &SessionRow, with_project: bool) -> String {
    let labels = if with_project {
        &model.project_labels
    } else {
        &model.session_labels
    };
    labels
        .get(&session.id)
        .cloned()
        .unwrap_or_else(|| client_present::session_name(&session.title).to_owned())
}
