//! Binding between workspace persistence and live client snapshots.
use crate::prelude::*;

use client_runtime::{ClientSnapshot, OutboxWriteState};
use client_state::re_exports::SessionId;
use client_state::view::{FailedDraft, Fetch, IntentId, Q, RemoteSource};

use crate::app::App;
use crate::persist::{LocalRecoveryId, RecoveredMessage, UiState, WorkspaceState};

impl App {
    /// State to save after refreshing recoverable text from an authoritative snapshot.
    pub(crate) fn checkpoint_snapshot(
        &mut self,
        snapshot: &ClientSnapshot,
    ) -> Result<UiState, Error> {
        self.checkpoint_recoveries(snapshot.all_failed_drafts(), |session, intent| {
            snapshot.master(session.master()).is_some_and(|master| {
                master.outbox().iter().any(|row| {
                    row.intent == intent
                        && snapshot.outbox_write_state(intent) == Some(OutboxWriteState::Durable)
                })
            })
        })
    }

    fn checkpoint_recoveries<'a>(
        &mut self,
        drafts: impl Iterator<Item = (Q<SessionId>, &'a FailedDraft)>,
        durable: impl Fn(Q<SessionId>, IntentId) -> bool,
    ) -> Result<UiState, Error> {
        let mut state = self.capture_ui_state();
        let workspace = &mut state.workspace;
        for (session, draft) in drafts {
            let source = (session, draft.intent);
            if durable(session, draft.intent) {
                if let Some(id) = self.recovery_sources.get(&source) {
                    workspace
                        .recovered_messages
                        .retain(|message| message.id != *id);
                }
                continue;
            }
            let id = match self.recovery_sources.get(&source) {
                Some(id) => *id,
                None => {
                    // Reserve ids in the live workspace even when the file write fails.
                    let id = self.workspace.allocate_recovery_id()?;
                    self.recovery_sources.insert(source, id);
                    id
                }
            };
            if !workspace
                .recovered_messages
                .iter()
                .any(|message| message.id == id)
            {
                workspace.recovered_messages.push(RecoveredMessage {
                    id,
                    session,
                    text: draft.text.to_string(),
                });
            }
        }
        workspace.next_recovery_id = self.workspace.next_recovery_id;
        Ok(state)
    }

    pub(crate) fn recovery_is_live(&self, id: LocalRecoveryId) -> bool {
        self.sink.is_some()
            && self
                .recovery_sources
                .iter()
                .any(|((session, intent), recovery)| {
                    *recovery == id
                        && self
                            .model
                            .failed_drafts(*session)
                            .any(|draft| draft.intent == *intent)
                })
    }

    /// Retains the saved recovery rows if shutdown fails and the window stays open.
    pub(crate) fn accept_checkpoint(&mut self, state: &UiState) {
        self.workspace
            .recovered_messages
            .clone_from(&state.workspace.recovered_messages);
        self.workspace.next_recovery_id = state.workspace.next_recovery_id;
    }

    /// Lookup for the recovery action, keyed independently of runtime intent ids.
    pub(crate) fn recovered_message(&self, id: LocalRecoveryId) -> Option<&RecoveredMessage> {
        self.workspace
            .recovered_messages
            .iter()
            .find(|message| message.id == id)
    }

    /// Session name used in a local recovery discard confirmation.
    pub(crate) fn recovered_session(&self, id: LocalRecoveryId) -> Option<Q<SessionId>> {
        self.recovered_message(id).map(|message| message.session)
    }

    pub(crate) fn restore_recovered(&mut self, id: LocalRecoveryId) {
        let Some(message) = self.recovered_message(id) else {
            return;
        };
        if self.active != Some(message.session) || !self.input.text().is_empty() {
            return;
        }
        let text = message.text.clone();
        self.input = iced::widget::text_editor::Content::with_text(&text);
        self.input.perform(iced::widget::text_editor::Action::Move(
            iced::widget::text_editor::Motion::DocumentEnd,
        ));
    }

    /// Removes one local recovery copy after the confirmation layer approves it.
    pub(crate) fn discard_recovered(&mut self, id: LocalRecoveryId) -> iced::Task<super::Message> {
        let before = self.workspace.recovered_messages.len();
        self.workspace
            .recovered_messages
            .retain(|message| message.id != id);
        if self.workspace.recovered_messages.len() != before {
            self.save()
        } else {
            iced::Task::none()
        }
    }

    /// Honors a cached match but waits for an authoritative absence before falling back.
    pub(crate) fn restore_active_from_snapshot(&mut self) {
        let Some(session) = self.restored_active else {
            return;
        };
        if self.model.row(session).is_some() {
            self.switch_to(session);
            return;
        }
        let missing = match self.model.snapshot.master(session.master()) {
            Some(master) => {
                let remote = master.session_list_remote();
                remote.source == RemoteSource::Live
                    && matches!(remote.fetch, Fetch::Idle)
                    && remote.value.is_some()
            }
            // Runtime startup loads every registry record before exposing the first feed.
            None => matches!(self.link, super::Link::Live(_)),
        };
        if missing {
            self.restored_active = None;
        }
    }

    pub(crate) fn restore_workspace(&mut self, workspace: &WorkspaceState) {
        self.collapsed = workspace.collapsed_projects.iter().copied().collect();
        self.active_pane = workspace
            .active_pane
            .filter(|pane| self.shown[*pane])
            .or_else(|| {
                crate::dock::Pane::ALL
                    .into_iter()
                    .find(|pane| self.shown[*pane])
            })
            .unwrap_or(crate::dock::Pane::Conversation);
        self.session_ui = workspace
            .composer_drafts
            .iter()
            .map(|draft| {
                (
                    draft.session,
                    crate::session_ui::SessionUi {
                        draft: draft.text.clone(),
                        ..crate::session_ui::SessionUi::default()
                    },
                )
            })
            .collect();
        if let Some(session) = self.active
            && let Some(ui) = self.session_ui.get(&session)
        {
            self.input = iced::widget::text_editor::Content::with_text(&ui.draft);
            self.input.perform(iced::widget::text_editor::Action::Move(
                iced::widget::text_editor::Motion::DocumentEnd,
            ));
        }
        self.catalog.overrides = workspace
            .composer_overrides
            .iter()
            .map(|kept| (kept.session, kept.overrides))
            .collect();
        self.onboarding.restore_workspace(workspace);
    }
}

#[cfg(test)]
mod tests;
