//! What each page needs before it can advance, and the data it reads.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Fetch, MasterPhase, ProfileView};

use crate::app::App;
use crate::connection::master_place;
use crate::form::{FieldIssue, Validate};
use crate::projects::ProfileChoice;

use super::{Kind, Page, Wizard, folder};

const MAX_TEXT: usize = 120;
const MAX_FOLDER: usize = 4096;
const MAX_BRANCH: usize = 255;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Field {
    Folder,
    Name,
    Branch,
    Wait,
    Title,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Issue {
    Folder(folder::ShapeIssue),
    MissingName,
    TextLimit,
    WaitRange,
    FolderLimit,
    BranchLimit,
}

impl Field {
    pub(super) const fn input_id(self) -> &'static str {
        match self {
            Self::Folder => "project-folder",
            Self::Name => "project-name",
            Self::Branch => "project-branch",
            Self::Wait => "session-approval-wait",
            Self::Title => "session-title",
        }
    }
}

impl Issue {
    fn text(self, field: Field) -> String {
        match self {
            Self::Folder(issue) => issue.text().into(),
            Self::MissingName => "Give the project a name".into(),
            Self::TextLimit if field == Field::Title => {
                format!("A title is at most {MAX_TEXT} UTF-8 bytes")
            }
            Self::TextLimit => format!("A name is at most {MAX_TEXT} UTF-8 bytes"),
            Self::FolderLimit => format!("A repository path is at most {MAX_FOLDER} UTF-8 bytes"),
            Self::BranchLimit => format!("A Git branch is at most {MAX_BRANCH} UTF-8 bytes"),
            Self::WaitRange => "Enter a wait between 30 and 86400 seconds".into(),
        }
    }
}

impl Validate for Wizard {
    type Field = Field;
    type Issue = Issue;

    fn validate(&self) -> Vec<FieldIssue<Field, Issue>> {
        let mut issues = Vec::new();
        if self.kind == Kind::Project {
            if let Err(issue) = folder::shape(&self.inputs().folder) {
                issues.push(FieldIssue {
                    field: Field::Folder,
                    issue: Issue::Folder(issue),
                });
            } else if self.inputs().folder.trim().len() > MAX_FOLDER {
                issues.push(FieldIssue {
                    field: Field::Folder,
                    issue: Issue::FolderLimit,
                });
            }
            let name = self.name_shown();
            if name.trim().is_empty() {
                issues.push(FieldIssue {
                    field: Field::Name,
                    issue: Issue::MissingName,
                });
            } else if name.trim().len() > MAX_TEXT {
                issues.push(FieldIssue {
                    field: Field::Name,
                    issue: Issue::TextLimit,
                });
            }
            if self.inputs().branch.trim().len() > MAX_BRANCH {
                issues.push(FieldIssue {
                    field: Field::Branch,
                    issue: Issue::BranchLimit,
                });
            }
        }
        if self.wait_change().is_none() {
            issues.push(FieldIssue {
                field: Field::Wait,
                issue: Issue::WaitRange,
            });
        }
        if self.inputs().title.trim().len() > MAX_TEXT {
            issues.push(FieldIssue {
                field: Field::Title,
                issue: Issue::TextLimit,
            });
        }
        issues
    }
}

impl Wizard {
    pub(super) fn field_issue(&self, field: Field) -> Option<String> {
        self.validate()
            .into_iter()
            .find(|issue| issue.field == field)
            .map(|issue| issue.issue.text(field))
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

    /// Whether the master runs on this computer, so its folders can be looked at.
    pub(crate) fn wizard_master_local(&self, master: Option<MasterId>) -> bool {
        self.connection
            .masters
            .iter()
            .find(|m| Some(m.id) == master)
            .is_some_and(|m| folder::is_local(&m.endpoints))
    }

    /// The model the wizard will use: the pick, the one just added, or the only one.
    pub(crate) fn wizard_profile(&self, w: &Wizard) -> Option<ProfileChoice> {
        if let Some(pick) = &w.inputs().profile {
            return Some(pick.clone());
        }
        if matches!(w.kind, Kind::Settings(_)) {
            return None;
        }
        let offers = self.catalog.offers.get(&w.inputs().master?)?;
        let [profile] = offers.profiles.as_slice() else {
            return None;
        };
        let id = *profile.id.id();
        offers
            .profiles
            .iter()
            .find(|p| *p.id.id() == id)
            .map(choice_of)
    }

    /// Why the folder cannot be used, by its shape or after a refusal.
    pub(crate) fn wizard_folder_issue(&self, w: &Wizard) -> Option<String> {
        w.field_issue(Field::Folder)
            .or_else(|| w.folder_error.map(|issue| issue.text().into()))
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

    fn wizard_project_issue(&self, w: &Wizard) -> Option<String> {
        let usable = w.inputs().project.is_some_and(|id| {
            self.model
                .list
                .projects
                .iter()
                .any(|p| p.id == id && !p.archived)
        });
        if w.inputs().project.is_some() && w.inputs().project == w.confirmed_project {
            return self.wizard_master_issue(w);
        }
        if !self.model.list.loaded {
            return Some("Reading your projects…".into());
        }
        if !usable {
            return Some("Choose a project".into());
        }
        self.wizard_master_issue(w)
    }

    pub(crate) fn wizard_name_issue(&self, w: &Wizard) -> Option<String> {
        w.field_issue(Field::Name)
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
                    None if matches!(w.kind, Kind::Settings(_)) => None,
                    None => Some("Choose a model".into()),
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

    fn wizard_page_issue(&self, w: &Wizard, page: Page) -> Option<String> {
        match page {
            Page::Project => self.wizard_project_issue(w),
            Page::Model => self.wizard_model_issue(w),
            Page::Mode => self.wizard_mode_issue(w),
            Page::Permissions => None,
            Page::Wait => w.field_issue(Field::Wait),
            Page::Title => w.field_issue(Field::Title),
            Page::Review => self.wizard_review_issue(w),
        }
    }

    fn wizard_review_issue(&self, w: &Wizard) -> Option<String> {
        let earlier = w.kind.pages().iter().filter(|p| **p != Page::Review);
        if let Some(issue) = earlier.filter_map(|p| self.wizard_page_issue(w, *p)).next() {
            return Some(issue);
        }
        None
    }

    /// Why the primary button of the current page is disabled.
    pub(crate) fn wizard_blocked(&self, w: &Wizard) -> Option<String> {
        if w.cleanup_failed {
            return Some("Use Cancel to retry removing what was created".into());
        }
        if w.checking.is_some() {
            return Some("Checking the folder…".into());
        }
        if w.busy() {
            return Some("Waiting for the master to confirm this request".into());
        }
        if w.edits_locked() {
            return self.wizard_master_issue(w);
        }
        match w.kind {
            Kind::Session if w.created.is_some() && w.page() == Page::Review => {
                w.field_issue(Field::Wait)
            }
            Kind::Session => self.wizard_page_issue(w, w.page()),
            Kind::Project => self
                .wizard_folder_issue(w)
                .or_else(|| self.wizard_name_issue(w))
                .or_else(|| w.field_issue(Field::Branch))
                .or_else(|| self.wizard_master_issue(w)),
            Kind::Settings(session) => {
                if w.existing.is_none() {
                    return Some("Load the current settings first".into());
                }
                if !self.model.row(session).is_some_and(|row| !row.archived) {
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
                    .or_else(|| {
                        (!self.wizard_settings_changed(w)).then(|| "Nothing changed yet".into())
                    })
            }
        }
    }

    fn wizard_settings_changed(&self, w: &Wizard) -> bool {
        w.inputs().mode != w.draft.baseline().mode
            || w.inputs().profile != w.draft.baseline().profile
            || !w.rules_missing().is_empty()
            || !w.removals().is_empty()
            || w.wait_changed()
    }
}
