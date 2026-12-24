//! What each layer kind does, defined once for every caller.
use crate::prelude::*;

use crate::approvals::Draft;
use crate::launch::Launch;

use super::super::App;
use super::Layer;

/// What closing a layer would lose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unsaved {
    Clean,
    /// Typed input: Esc asks first, window close counts it.
    Dirty,
    /// A request in flight: Esc does nothing, window close counts it.
    Busy,
}

/// Whether a connection is being set up, which only the connect form waits on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Connecting {
    Idle,
    InFlight,
}

impl Layer {
    pub(crate) fn unsaved(&self, connecting: Connecting) -> Unsaved {
        let (busy, dirty) = match self {
            Self::Profiles(form) => (form.submitting_request(), form.dirty()),
            Self::Wizard(wizard) => (wizard.busy(), wizard.dirty()),
            // A created invite leaves nothing to wait for.
            Self::Device(form) => (form.invite.is_none() && form.busy(), form.dirty()),
            Self::ConnectForm(form) => (connecting == Connecting::InFlight, form.dirty()),
            Self::DeviceRename(form) => (form.busy(), form.dirty()),
            Self::ProjectRename(edit) => (false, edit.dirty()),
            Self::SessionRename(edit) => (false, edit.dirty()),
            // Whitespace edits count: they are still the user's typing.
            Self::Resend(edit) => (false, edit.content.text() != edit.original),
            Self::QueueEdit(edit) => (false, edit.content.text() != edit.original),
            Self::ApprovalEditor(editor) => match &editor.1 {
                Draft::Deny(reason) => (false, !reason.is_empty()),
                Draft::Remember(_) => (false, true),
            },
            Self::ModelServer(form) => (form.busy(), form.dirty()),
            Self::Environment(page) => (page.busy(), page.dirty()),
            Self::NewSession(screen) => (screen.launch.as_ref().is_some_and(Launch::busy), false),
            Self::Settings(_)
            | Self::Palette(_)
            | Self::Projects(_)
            | Self::Masters
            | Self::FolderPicker(_)
            | Self::Defaults(_)
            | Self::Files(_)
            | Self::RevokeDevice(_)
            | Self::RemoveMaster(_)
            | Self::Sidebar
            | Self::SessionMenu(_)
            | Self::DeleteSession(_)
            | Self::Choices(_)
            | Self::Confirmation(_)
            | Self::CloseConsent(_) => (false, false),
        };
        if busy {
            Unsaved::Busy
        } else if dirty {
            Unsaved::Dirty
        } else {
            Unsaved::Clean
        }
    }
}

impl App {
    pub(crate) fn unsaved(&self, layer: &Layer) -> Unsaved {
        let connecting = if self.connection.starting_local || self.connection.pairing.is_some() {
            Connecting::InFlight
        } else {
            Connecting::Idle
        };
        layer.unsaved(connecting)
    }
}

#[cfg(test)]
mod tests;
