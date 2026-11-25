//! Wizard actions and exactly matched mutation outcomes.
use crate::prelude::*;

use super::{Kind, Step, Wizard, WizardMsg};
use crate::app::App;
use client_state::view::{
    ClientEvent, Intent, IntentReply, IntentStatus, MasterPhase, Mutation, ProfileChange,
    SessionPolicyChoice,
};

impl App {
    pub(crate) fn wizard_event(&mut self, event: &ClientEvent) {
        let ClientEvent::Intent { id, status } = event else {
            return;
        };
        let Some(w) = self
            .catalog
            .wizard
            .as_mut()
            .filter(|w| w.pending == Some(*id))
        else {
            return;
        };
        match status {
            IntentStatus::Completed(IntentReply::Project(project, _))
                if w.kind == Kind::Project && w.project.is_none() =>
            {
                w.pending = None;
                w.project = Some(project.id);
                w.note = Some("Project registered; creating its first session…".into());
                // Project rows can arrive after this reply; creation uses the
                // confirmed project id rather than waiting for a snapshot.
                let mutation = Mutation::CreateSession {
                    project: project.id,
                    title: None,
                    policy: Some(SessionPolicyChoice {
                        mode: w.mode,
                        default_profile: w
                            .profile
                            .as_ref()
                            .and_then(super::super::ProfileChoice::profile),
                    }),
                };
                let result = self
                    .sink
                    .as_ref()
                    .map(|sink| sink.submit(Intent::Mutate(mutation)));
                match result {
                    Some(Ok(id)) => w.pending = Some(id),
                    Some(Err(error)) => {
                        w.note = Some(format!(
                            "Project registered; session not sent: {error}. Retry after the project appears, or close and use New session"
                        ))
                    }
                    None => {
                        w.note = Some("Project registered; reconnect and use New session".into())
                    }
                }
            }
            IntentStatus::Completed(IntentReply::Session(row, _))
                if !matches!(w.kind, Kind::Settings(_)) =>
            {
                let session = row.id;
                self.catalog.wizard = None;
                self.switch_to(session);
                self.open_active();
            }
            IntentStatus::Completed(IntentReply::Enqueued(..))
                if matches!(w.kind, Kind::Settings(_)) =>
            {
                self.catalog.wizard = None;
                self.notice = Some("Session settings queued. Existing composer overrides still apply to your next turns".into());
            }
            IntentStatus::Conflict(_) => {
                let Some(master) = w.master else {
                    return;
                };
                let intent = Intent::ResolveConflict {
                    master,
                    intent: *id,
                    resolution: client_state::view::ConflictResolution::Discard,
                };
                if let Some(sink) = &self.sink {
                    match sink.submit(intent) {
                        Ok(_) => w.note = Some("Conflicting request discarded; waiting for its final outcome before retrying".into()),
                        Err(error) => { w.pending = None; w.uncertain = true; w.note = Some(format!("Could not discard conflict: {error}. Close and inspect the session queue before continuing")); }
                    }
                }
            }
            IntentStatus::Failed(failure) => {
                w.pending = None;
                w.uncertain = matches!(
                    failure,
                    client_state::view::IntentFailure::Timeout
                        | client_state::view::IntentFailure::ConnectionLost
                );
                if w.uncertain {
                    w.note = Some("The connection stopped before the outcome was confirmed. Close and reconnect, then inspect projects, sessions and the queue before starting again; the request may have committed".into());
                    return;
                }
                w.note = Some(format!(
                    "Request failed: {failure}. {}",
                    if w.kind == Kind::Project && w.project.is_some() {
                        "The project remains registered; retry creating the session or close and use New session"
                    } else {
                        "Review your choices and retry"
                    }
                ));
            }
            IntentStatus::Completed(_) => {
                w.pending = None;
                w.uncertain = true;
                w.note = Some(
                    "Unexpected reply; inspect the project/session list before retrying".into(),
                );
            }
            _ => {}
        }
    }
}
