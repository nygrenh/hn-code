//! Project unarchive from the project dialog, against the shown revision.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::ProjectId;
use client_state::view::{
    Intent, IntentFailure, Mutation, PreconditionView, ProjectView, Q, RpcFailureDetail,
};

use crate::app::App;

use super::state::Tracked;

/// Why an unarchive lost a race, for the dialog note; `None` for other failures.
pub(crate) fn conflict_note(failure: &IntentFailure) -> Option<String> {
    let IntentFailure::Conflict(rpc) = failure else {
        return None;
    };
    Some(match rpc.detail {
        RpcFailureDetail::Precondition(PreconditionView::Revision(now)) => {
            format!("The project changed elsewhere (revision {now}); try again once it refreshes")
        }
        _ => format!("Project not unarchived: {failure}"),
    })
}

impl App {
    /// Unarchives an archived `project` at its shown revision.
    pub(super) fn project_unarchive(&mut self, project: Q<ProjectId>) {
        let Some(revision) = self
            .model
            .list
            .projects
            .iter()
            .find(|p| p.id == project && p.archived)
            .map(|p| p.revision)
        else {
            return;
        };
        let unarchive = Mutation::UnarchiveProject {
            project,
            expected_revision: revision,
        };
        self.catalog_submit(
            Intent::Mutate(unarchive),
            Tracked::UnarchiveProject(project),
        );
    }

    /// Notes an unarchived project in the dialog.
    pub(super) fn project_unarchived(&mut self, project: &ProjectView) {
        if let Some(dialog) = &mut self.catalog.dialog {
            dialog.note = Some(format!("Unarchived {}", project.name));
        }
    }

    /// Puts a lost race in the dialog; `false` when it is not one or no dialog shows it.
    pub(super) fn project_unarchive_failed(&mut self, failure: &IntentFailure) -> bool {
        let (Some(note), Some(dialog)) = (conflict_note(failure), &mut self.catalog.dialog) else {
            return false;
        };
        dialog.note = Some(note);
        true
    }
}
