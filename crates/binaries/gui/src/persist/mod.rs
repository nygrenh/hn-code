//! Layout and preferences saved between runs, in the client config directory.
//!
//! Loading is lenient: a missing, oversized, unreadable or corrupt file, or any bad field,
//! yields defaults for that part plus a warning. Saving replaces the file atomically.
use crate::prelude::*;

use std::fmt;

use crate::dock::{Node, Panes};
use crate::layouts::{self, Layout};
use crate::settings::Settings;

#[cfg(test)]
pub(crate) use codec::{parse, render};
pub(crate) use file::{load, save};
pub(crate) use logo::{load as load_logo, save as save_logo};
pub(crate) use workspace::{
    ComposerDraft, ComposerOverride, LocalRecoveryId, RecoveredMessage, WorkspaceState,
};
mod codec;
mod file;
mod logo;
mod stored;
mod workspace;

/// Largest state file read or written; larger states are rejected.
pub(crate) const MAX_STATE_BYTES: u64 = 1024 * 1024;
const STATE_VERSION: u16 = 1;

/// Everything the GUI keeps between runs.
#[derive(Clone, PartialEq)]
pub(crate) struct UiState {
    pub(crate) layout: Node,
    pub(crate) shown: Panes<bool>,
    pub(crate) sidebar: bool,
    pub(crate) settings: Settings,
    pub(crate) layouts: Vec<Layout>,
    pub(crate) workspace: WorkspaceState,
}

impl fmt::Debug for UiState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UiState")
            .field("layout", &self.layout)
            .field("shown", &self.shown)
            .field("sidebar", &self.sidebar)
            .field("settings", &self.settings)
            .field("layouts", &self.layouts)
            .field("workspace", &self.workspace)
            .finish()
    }
}

impl Default for UiState {
    fn default() -> Self {
        let layout = layouts::default_layout();
        Self {
            layout: layout.tree,
            shown: layout.shown,
            sidebar: true,
            settings: Settings::default(),
            layouts: Vec::new(),
            workspace: WorkspaceState::default(),
        }
    }
}

/// A loaded state and what had to be replaced by defaults.
#[derive(Debug, Default)]
pub(crate) struct Loaded {
    pub(crate) state: UiState,
    pub(crate) warnings: Vec<StateWarning>,
}

#[derive(Clone, Debug)]
pub(crate) enum StateWarning {
    Read(std::sync::Arc<Error>),
    Corrupt,
    Layout,
    Sidebar,
    Settings,
    SavedLayout,
    Workspace,
    Version,
    TooLarge,
}

impl StateWarning {
    pub(crate) fn wording(&self) -> client_present::Wording {
        use client_present::Wording;
        match self {
            Self::Read(error) => Wording::label("Window preferences could not be read")
                .with_detail(error.to_string()),
            Self::Corrupt => {
                Wording::label("Saved preferences are unreadable. Defaults are in use")
            }
            Self::Layout => Wording::label("The window layout could not be restored"),
            Self::Sidebar => Wording::label("The sidebar preference could not be restored"),
            Self::Settings => Wording::label("Appearance settings could not be restored"),
            Self::SavedLayout => Wording::label("A saved layout could not be restored"),
            Self::Workspace => Wording::label("Workspace preferences could not be restored"),
            Self::Version => {
                Wording::label("Saved preferences use an unsupported version. Defaults are in use")
            }
            Self::TooLarge => {
                Wording::label("Saved preferences are too large. Defaults are in use")
            }
        }
    }
}
