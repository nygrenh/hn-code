//! Plain-language names the GUI shows for modes and sessions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Mode, SessionRow};

use crate::connection::master_place;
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

/// A visible master name, with an identity fallback for missing or blank names.
pub(crate) fn master_label(model: &Model, master: MasterId) -> String {
    if let Some(name) = model
        .master(master)
        .map(|row| row.label.trim())
        .filter(|name| !name.is_empty())
    {
        name.to_owned()
    } else {
        let fingerprint: String = master.to_string().chars().take(8).collect();
        format!("Unnamed master ({fingerprint})")
    }
}

/// Adds master attribution to a label used outside a master group.
pub(crate) fn with_master(model: &Model, master: MasterId, label: String) -> String {
    if model.masters.len() > 1 {
        format!("{label} on {}", master_place(&master_label(model, master)))
    } else {
        label
    }
}
