//! Unsaved forms that a workspace checkpoint cannot reconstruct.
use crate::prelude::*;

use crate::app::{App, Layer};

pub(super) fn count(app: &App) -> usize {
    app.layers
        .iter()
        .filter(|layer| match layer {
            Layer::Profiles(form) => form.dirty() || form.submitting_request(),
            Layer::Wizard(wizard) => wizard.dirty() || wizard.busy(),
            Layer::Device(form) => form.dirty(),
            Layer::ConnectForm(form) => form.dirty(),
            Layer::DeviceRename(form) => form.dirty() || form.busy(),
            Layer::ProjectRename(form) => form.dirty(),
            Layer::SessionRename(rename) => app
                .model
                .row(rename.0)
                .is_none_or(|row| row.title != rename.1),
            Layer::Resend(edit) => edit.content.text() != edit.original,
            Layer::QueueEdit(edit) => edit.content.text() != edit.original,
            Layer::ApprovalEditor(editor) => match &editor.1 {
                crate::approvals::Draft::Deny(reason) => !reason.is_empty(),
                crate::approvals::Draft::Remember(_) => true,
            },
            Layer::NewSession(screen) => screen
                .launch
                .as_ref()
                .is_some_and(crate::launch::Launch::busy),
            Layer::Settings(_)
            | Layer::Palette(_)
            | Layer::Projects(_)
            | Layer::Masters
            | Layer::FolderPicker(_)
            | Layer::Defaults(_)
            | Layer::RevokeDevice(_)
            | Layer::RemoveMaster(_)
            | Layer::Sidebar
            | Layer::SessionMenu(_)
            | Layer::DeleteSession(_)
            | Layer::Choices(_)
            | Layer::Confirmation(_)
            | Layer::CloseConsent(_) => false,
        })
        .count()
}
