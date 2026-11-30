//! Leaving a wizard: the question after a partial commit, and what to remove.
use crate::prelude::*;

use client_state::view::{ConflictResolution, Intent, Mutation};

use crate::app::App;
use crate::projects::Tracked;
use crate::wizard::{Effect, Nav, Submission};

use super::Leave;

impl App {
    /// Whether `nav` asks to close the wizard rather than to step back.
    pub(super) fn wizard_closes(&self, nav: Nav) -> bool {
        let Some(w) = self.catalog.wizard.as_ref() else {
            return false;
        };
        let failed = w.flow.submission.failed().is_some();
        match nav {
            Nav::Cancel => true,
            Nav::Esc => w.busy() || self.wizard_done(w) || (w.flow.current() == 0 && !failed),
            _ => false,
        }
    }

    pub(crate) fn wizard_done(&self, w: &super::Wizard) -> bool {
        matches!(w.flow.submission, Submission::Done)
    }

    /// Handles a request to close: closes at once, or asks first.
    pub(super) fn wizard_close(&mut self, nav: Nav) {
        let Some(w) = self.catalog.wizard.as_mut() else {
            return;
        };
        if matches!(w.flow.submission, Submission::Done) {
            self.catalog.wizard = None;
        } else if w.busy() || w.partial() {
            w.leaving = true;
        } else if matches!(w.flow.update(nav, None), Effect::Cancel) {
            self.wizard_drop_conflict();
            self.catalog.wizard = None;
        }
    }

    /// Drops a change the master held back, when the user gives it up.
    pub(super) fn wizard_drop_conflict(&mut self) {
        let Some(w) = self.catalog.wizard.as_mut().filter(|w| w.conflict) else {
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
        let Some(w) = self.catalog.wizard.as_mut() else {
            return;
        };
        w.leaving = false;
        let (busy, session, project) = (w.busy(), w.created, w.registered);
        match choice {
            Leave::Stay => return,
            Leave::Keep if busy => {
                self.notice =
                    Some("Closed. What was already sent may still appear in your lists.".into());
            }
            Leave::Keep => {}
            Leave::Remove => {
                if let Some(session) = session {
                    let delete = Intent::Mutate(Mutation::DeleteSession { session });
                    self.catalog_submit(delete, Tracked::Delete(session));
                }
                if let Some(project) = project {
                    let archive = Intent::Mutate(Mutation::ArchiveProject { project });
                    self.catalog_submit(archive, Tracked::ArchiveProject(project));
                }
            }
        }
        self.wizard_drop_conflict();
        self.catalog.wizard = None;
    }
}
