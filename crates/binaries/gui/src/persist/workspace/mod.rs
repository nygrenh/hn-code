//! User-owned workspace facts retained between GUI launches.
use crate::prelude::*;

use std::fmt;
use std::num::NonZeroU64;

use crate::dock::Pane;
use crate::onboarding::Step;
use client_state::re_exports::{MasterId, ProjectId, SessionId};
use client_state::view::{Q, TurnOverrides};

/// Session and setup facts kept by the user between launches.
#[derive(Clone, PartialEq)]
pub(crate) struct WorkspaceState {
    pub(crate) active_session: Option<Q<SessionId>>,
    pub(crate) collapsed_projects: Vec<Q<ProjectId>>,
    pub(crate) active_pane: Option<Pane>,
    pub(crate) composer_drafts: Vec<ComposerDraft>,
    /// Mode and model chosen from the composer, per session.
    pub(crate) composer_overrides: Vec<ComposerOverride>,
    /// Ordered local copies that are not backed by a verified durable outbox row.
    pub(crate) recovered_messages: Vec<RecoveredMessage>,
    /// Next local recovery id; `None` means the id space is exhausted.
    pub(crate) next_recovery_id: Option<LocalRecoveryId>,
    pub(crate) selected_setup_master: Option<MasterId>,
    pub(crate) setup: Vec<SetupProgress>,
    pub(crate) checklist_dismissed: bool,
}

#[derive(Clone, PartialEq)]
pub(crate) struct ComposerDraft {
    pub(crate) session: Q<SessionId>,
    pub(crate) text: String,
}

/// A composer mode or model override kept across restarts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ComposerOverride {
    pub(crate) session: Q<SessionId>,
    pub(crate) overrides: TurnOverrides,
}

#[derive(Clone, PartialEq)]
pub(crate) struct RecoveredMessage {
    pub(crate) id: LocalRecoveryId,
    pub(crate) session: Q<SessionId>,
    pub(crate) text: String,
}

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct LocalRecoveryId(NonZeroU64);

impl LocalRecoveryId {
    /// Creates a local recovery id from its stable nonzero value.
    ///
    /// # Errors
    ///
    /// Returns `ErrorKind::LocalState` when `value` is zero.
    pub(crate) fn new(value: u64) -> Result<Self, Error> {
        NonZeroU64::new(value)
            .map(Self)
            .ok_or_else(|| gui_err!(LocalState, "local recovery id is zero"))
    }

    pub(crate) const fn get(self) -> u64 {
        self.0.get()
    }
}

impl WorkspaceState {
    /// Allocates the next persistent local recovery identity.
    ///
    /// # Errors
    ///
    /// Returns `ErrorKind::LocalState` when the id space is exhausted, the next id
    /// is already in use, or the stored sequence is behind an existing id.
    pub(crate) fn allocate_recovery_id(&mut self) -> Result<LocalRecoveryId, Error> {
        let id = self
            .next_recovery_id
            .ok_or_else(|| gui_err!(LocalState, "local recovery id space is exhausted"))?;
        if self
            .recovered_messages
            .iter()
            .any(|message| message.id == id)
        {
            return Err(gui_err!(LocalState, "local recovery id is already in use"));
        }
        if self
            .recovered_messages
            .iter()
            .any(|message| message.id.get() >= id.get())
        {
            return Err(gui_err!(
                LocalState,
                "local recovery id sequence is invalid"
            ));
        }
        self.next_recovery_id = id
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .map(LocalRecoveryId);
        Ok(id)
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct SetupProgress {
    pub(crate) master: MasterId,
    pub(crate) skipped: Vec<Step>,
    pub(crate) completed: bool,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            active_session: None,
            collapsed_projects: Vec::new(),
            active_pane: None,
            composer_drafts: Vec::new(),
            composer_overrides: Vec::new(),
            recovered_messages: Vec::new(),
            next_recovery_id: Some(LocalRecoveryId(NonZeroU64::MIN)),
            selected_setup_master: None,
            setup: Vec::new(),
            checklist_dismissed: false,
        }
    }
}

impl fmt::Debug for LocalRecoveryId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("LocalRecoveryId")
            .field(&self.get())
            .finish()
    }
}

impl fmt::Debug for ComposerDraft {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComposerDraft")
            .field("session", &self.session)
            .field("text", &"<redacted>")
            .finish()
    }
}

impl fmt::Debug for RecoveredMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecoveredMessage")
            .field("id", &self.id)
            .field("session", &self.session)
            .field("text", &"<redacted>")
            .finish()
    }
}

impl fmt::Debug for SetupProgress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SetupProgress")
            .field("master", &self.master)
            .field("skipped", &self.skipped)
            .field("completed", &self.completed)
            .finish()
    }
}

impl fmt::Debug for WorkspaceState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkspaceState")
            .field("active_session", &self.active_session)
            .field("collapsed_projects", &self.collapsed_projects)
            .field("active_pane", &self.active_pane)
            .field("composer_draft_count", &self.composer_drafts.len())
            .field("composer_overrides", &self.composer_overrides)
            .field("recovered_message_count", &self.recovered_messages.len())
            .field("next_recovery_id", &self.next_recovery_id)
            .field("selected_setup_master", &self.selected_setup_master)
            .field("setup", &self.setup)
            .field("checklist_dismissed", &self.checklist_dismissed)
            .finish()
    }
}
