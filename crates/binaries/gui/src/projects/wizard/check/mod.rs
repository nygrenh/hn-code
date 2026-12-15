//! What each page needs before it can advance, and the data it reads.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Fetch, MasterPhase, ProfileView};

use crate::app::App;
use crate::connection::master_place;
use crate::form::{FieldIssue, Validate};
use crate::projects::ProfileChoice;

use super::Wizard;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Field {
    Wait,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Issue {
    WaitRange,
}

impl Field {
    pub(super) const fn input_id(self) -> &'static str {
        "session-approval-wait"
    }
}

impl Issue {
    const fn text(self) -> &'static str {
        "Enter a wait between 30 and 86400 seconds"
    }
}

impl Validate for Wizard {
    type Field = Field;
    type Issue = Issue;

    fn validate(&self) -> Vec<FieldIssue<Field, Issue>> {
        if self.wait_change().is_none() {
            return vec![FieldIssue {
                field: Field::Wait,
                issue: Issue::WaitRange,
            }];
        }
        Vec::new()
    }
}

impl Wizard {
    pub(super) fn field_issue(&self, field: Field) -> Option<String> {
        self.validate()
            .into_iter()
            .find(|issue| issue.field == field)
            .map(|issue| issue.issue.text().to_owned())
    }
}

/// A profile as the pickers list it.
pub(crate) fn choice_of(profile: &ProfileView) -> ProfileChoice {
    ProfileChoice::Profile(
        *profile.id.id(),
        format!("{} · {}", profile.name, profile.model),
    )
}

impl App {
    /// Where the master is, to follow "on", "from" or "for".
    pub(crate) fn wizard_master_label(&self, master: Option<MasterId>) -> String {
        self.model
            .masters
            .iter()
            .find(|m| Some(m.id) == master)
            .map_or_else(|| "the master".into(), |m| master_place(&m.label))
    }

    fn wizard_master_ready(&self, master: Option<MasterId>) -> bool {
        self.model
            .masters
            .iter()
            .any(|m| Some(m.id) == master && matches!(m.phase, MasterPhase::Ready))
    }

    /// The model the form will use: the pick, if any.
    pub(crate) fn wizard_profile(&self, w: &Wizard) -> Option<ProfileChoice> {
        w.inputs().profile.clone()
    }

    fn wizard_master_issue(&self, w: &Wizard) -> Option<String> {
        let Some(master) = w.inputs().master else {
            return Some("Connect a master first".into());
        };
        (!self.wizard_master_ready(Some(master))).then(|| {
            format!(
                "Waiting for {} to connect",
                self.wizard_master_label(Some(master))
            )
        })
    }

    fn wizard_model_issue(&self, w: &Wizard) -> Option<String> {
        if let Some(issue) = self.wizard_master_issue(w) {
            return Some(issue);
        }
        let master = w.inputs().master?;
        let label = self.wizard_master_label(Some(master));
        let remote = self.profile_count_remote(master);
        match (remote.value, remote.fetch) {
            (None, Fetch::Idle | Fetch::InFlight) => {
                Some(format!("Reading your models from {label}…"))
            }
            (None, Fetch::Failed(_)) => Some(format!("Could not read the models from {label}")),
            (Some(0), _) => Some("Add a model to continue".into()),
            (Some(_), _) => {
                let profile = self.wizard_profile(w);
                let offered = self.catalog.offers.get(&master);
                match profile.as_ref().and_then(ProfileChoice::profile) {
                    None => None,
                    Some(id)
                        if offered.is_some_and(|o| o.profiles.iter().any(|p| *p.id.id() == id)) =>
                    {
                        None
                    }
                    Some(_) => Some("That model is gone. Choose another".into()),
                }
            }
        }
    }

    fn wizard_mode_issue(&self, w: &Wizard) -> Option<String> {
        let master = w.inputs().master?;
        let label = self.wizard_master_label(Some(master));
        let modes = self.catalog.offers.get(&master).map(|o| &o.modes);
        match modes {
            None => Some(format!("Reading what is offered on {label}…")),
            Some(modes) if modes.is_empty() => Some(format!("Reading what is offered on {label}…")),
            Some(modes) if !modes.contains(&w.inputs().mode) => {
                Some(format!("That way of working is not offered on {label}"))
            }
            Some(_) => None,
        }
    }

    /// Why the primary button of the form is disabled.
    pub(crate) fn wizard_blocked(&self, w: &Wizard) -> Option<String> {
        if w.busy() {
            return Some("Waiting for the master to confirm this request".into());
        }
        if w.edits_locked() {
            return self.wizard_master_issue(w);
        }
        if w.existing.is_none() {
            return Some("Load the current settings first".into());
        }
        if !self.model.row(w.session).is_some_and(|row| !row.archived) {
            return Some("The session is no longer available".into());
        }
        self.wizard_master_issue(w)
            .or_else(|| {
                (w.inputs().profile != w.draft.baseline().profile)
                    .then(|| self.wizard_model_issue(w))
                    .flatten()
            })
            .or_else(|| {
                (w.inputs().mode != w.draft.baseline().mode)
                    .then(|| self.wizard_mode_issue(w))
                    .flatten()
            })
            .or_else(|| w.field_issue(Field::Wait))
            .or_else(|| (!self.wizard_settings_changed(w)).then(|| "Nothing changed yet".into()))
    }

    fn wizard_settings_changed(&self, w: &Wizard) -> bool {
        w.inputs().mode != w.draft.baseline().mode
            || w.inputs().profile != w.draft.baseline().profile
            || !w.rules_missing().is_empty()
            || !w.removals().is_empty()
            || w.wait_changed()
    }
}
