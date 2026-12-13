//! Closing a form and cleaning up an acknowledged partial session.
use crate::prelude::*;

use client_state::view::{Intent, IntentId, IntentReply, IntentStatus, Mutation, Q};

use crate::app::App;
use crate::wizard::Nav;

use super::Leave;

impl App {
    pub(super) fn wizard_closes(&self, nav: Nav) -> bool {
        matches!(nav, Nav::Cancel | Nav::Esc)
    }

    pub(super) fn wizard_close(&mut self, _nav: Nav) {
        let Some(w) = self.layers.wizard() else {
            return;
        };
        if w.busy() || w.partial() {
            self.layers
                .set_confirmation(Some(crate::app::Confirmation::LeaveWizard));
        } else if w.dirty() {
            self.ask_discard();
        } else {
            self.wizard_discard();
        }
    }

    pub(super) fn wizard_discard(&mut self) {
        let Some(owner) = self.layers.wizard_id() else {
            return;
        };
        self.complete_form(owner, None);
    }

    pub(super) fn wizard_leave(&mut self, choice: Leave) {
        if self.layers.confirmation() != Some(&crate::app::Confirmation::LeaveWizard) {
            return;
        }
        let Some((busy, session)) = self.layers.wizard().map(|w| (w.busy(), w.created)) else {
            return;
        };
        self.layers.set_confirmation(None);
        match choice {
            Leave::Stay => return,
            Leave::Keep if busy => {
                self.notice(
                    crate::app::Severity::Info,
                    crate::app::Cause::WizardClosedWhileSending,
                    None,
                );
            }
            Leave::Keep => {}
            Leave::Remove if !busy => {
                if session.is_some()
                    || self
                        .layers
                        .wizard()
                        .is_some_and(|w| w.confirmed_project.is_some())
                {
                    self.wizard_remove_partial();
                    return;
                }
            }
            Leave::Remove => return,
        }
        self.wizard_discard();
    }

    fn wizard_remove_partial(&mut self) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        let request = match (w.created, w.confirmed_project) {
            (Some(session), _) => Mutation::DeleteSession { session },
            (None, Some(project)) => Mutation::ArchiveProject { project },
            (None, None) => {
                self.wizard_discard();
                return;
            }
        };
        let master = request.master();
        let sent = self
            .sink
            .as_ref()
            .and_then(|sink| match sink.submit(Intent::Mutate(request)) {
                Ok(id) => Some(Q::new(master, id)),
                Err(error) => {
                    tracing::warn!(%error, "could not submit partial session cleanup");
                    None
                }
            });
        w.cleanup = sent;
        w.cleanup_failed = sent.is_none();
        if w.cleanup_failed {
            self.layers
                .set_confirmation(Some(crate::app::Confirmation::LeaveWizard));
        }
    }

    pub(super) fn wizard_cleanup_event(&mut self, id: IntentId, status: &IntentStatus) -> bool {
        let Some(w) = self
            .layers
            .wizard_mut()
            .filter(|w| w.cleanup.is_some_and(|pending| *pending.id() == id))
        else {
            return false;
        };
        match status {
            IntentStatus::Completed(IntentReply::SessionDeleted(session, _))
                if w.created == Some(*session) =>
            {
                w.cleanup = None;
                w.created = None;
                self.forget_session(*session);
                self.wizard_remove_partial();
            }
            IntentStatus::Completed(IntentReply::Project(project, _))
                if w.confirmed_project == Some(project.id) && project.archived =>
            {
                w.cleanup = None;
                w.confirmed_project = None;
                self.wizard_discard();
            }
            IntentStatus::Failed(_) | IntentStatus::Completed(_) => {
                w.cleanup = None;
                w.cleanup_failed = true;
                self.layers
                    .set_confirmation(Some(crate::app::Confirmation::LeaveWizard));
            }
            _ => {}
        }
        true
    }
}
