//! Leaving a wizard: the question after a partial commit, and what to remove.
use crate::prelude::*;

use client_state::view::{ConflictResolution, Intent, Mutation};

use crate::app::App;
use crate::wizard::{Effect, Nav, Submission};

use super::Leave;

impl App {
    /// Whether `nav` asks to close the wizard rather than to step back.
    pub(super) fn wizard_closes(&self, nav: Nav) -> bool {
        if self.layers.wizard().is_none() {
            return false;
        }

        matches!(nav, Nav::Cancel | Nav::Esc)
    }

    pub(crate) fn wizard_done(&self, w: &super::Wizard) -> bool {
        matches!(w.flow.submission, Submission::Done)
    }

    /// Handles a request to close: closes at once, or asks first.
    pub(super) fn wizard_close(&mut self, nav: Nav) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        if matches!(w.flow.submission, Submission::Done) {
            self.layers.set_wizard(None);
        } else if w.busy() || w.partial() {
            self.layers
                .set_confirmation(Some(crate::app::Confirmation::LeaveWizard));
        } else {
            match w.flow.update(nav, None) {
                Effect::Cancel => {
                    self.wizard_drop_conflict();
                    self.layers.set_wizard(None);
                }
                Effect::ConfirmDiscard => self.ask_discard(),
                _ => {}
            }
        }
    }

    /// Drops a change the master held back, when the user gives it up.
    pub(super) fn wizard_drop_conflict(&mut self) {
        let Some(w) = self.layers.wizard_mut().filter(|w| w.conflict) else {
            return;
        };
        let (master, pending) = (w.master, w.pending.take());
        w.conflict = false;
        if let (Some(master), Some(intent), Some(sink)) = (master, pending, &self.sink) {
            let resolution = ConflictResolution::Discard;
            drop(sink.submit(Intent::ResolveConflict {
                master,
                intent,
                resolution,
            }));
        }
    }

    /// Applies the answer to the leave question.
    pub(super) fn wizard_leave(&mut self, choice: Leave) {
        let Some((busy, session, project)) = self
            .layers
            .wizard()
            .map(|w| (w.busy(), w.created, w.registered))
        else {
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
            Leave::Remove => {
                if let Some(session) = session {
                    let delete = Intent::Mutate(Mutation::DeleteSession { session });
                    self.submit(delete);
                }
                if let Some(project) = project {
                    let archive = Intent::Mutate(Mutation::ArchiveProject { project });
                    self.submit(archive);
                }
            }
        }
        self.wizard_drop_conflict();
        self.layers.set_wizard(None);
    }
}
