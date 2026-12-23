//! Project rename, archive and unarchive from the project dialog.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::ProjectId;
use client_state::view::{CapturePhase, Mutation, ProjectView, Q};
use iced::widget::operation;
use iced::{Element, Task};

use crate::app::{App, Message};
use crate::ui::{
    Action, ActionKind, ActionState, Ctx, Field, FieldState, ListRow, Modal, ModalSize, Tone,
};

use super::dialog::DialogMsg;
use super::state::CatalogMsg;

/// Project rename field id.
pub(crate) const PROJECT_RENAME_ID: &str = "rename-project";

fn msg(m: DialogMsg) -> Message {
    Message::Catalog(CatalogMsg::Dialog(m))
}

impl App {
    /// Starts renaming `project` from its current name.
    pub(super) fn project_rename_start(&mut self, project: Q<ProjectId>) -> Task<Message> {
        let Some(name) = self.project(project).map(|p| p.name.clone()) else {
            return Task::none();
        };
        if self.layers.dialog().is_none() {
            return Task::none();
        }
        self.layers
            .set_project_rename(Some(crate::app::NameEdit::new(project, name)));
        operation::focus(PROJECT_RENAME_ID)
    }

    /// Sends the rename against the revision shown; an empty or unchanged name
    /// sends nothing.
    pub(super) fn project_rename_submit(&mut self) {
        let Some(edit) = self.layers.take_project_rename() else {
            return;
        };
        let project = edit.target;
        let name = edit.name.trim().to_owned();
        let Some(revision) = self
            .project(project)
            .filter(|p| !name.is_empty() && p.name != name)
            .map(|p| p.revision)
        else {
            return;
        };
        let update = Mutation::UpdateProject {
            project,
            expected_revision: revision,
            name: Some(name),
        };
        self.submit(client_state::view::Intent::Mutate(update));
    }

    /// Archives `project`. The master refuses while it has unarchived
    /// sessions, so that is refused here first.
    pub(super) fn project_archive(&mut self, project: Q<ProjectId>) {
        let before = self.project_archive_snapshot(project);
        let live = self.live_sessions(project);
        if live > 0 {
            if let Some(dialog) = self.layers.dialog_mut() {
                dialog.note = Some(super::DialogFeedback::ActiveSessions(live));
            }
            return;
        }
        if let Some(id) = self.submit_id(client_state::view::Intent::Mutate(
            Mutation::ArchiveProject { project },
        )) && let Some(before) = before
        {
            self.pending_archive(id, crate::app::PendingArchive::Project(before));
        }
    }

    /// Unarchived sessions listed in `project`.
    pub(crate) fn live_sessions(&self, project: Q<ProjectId>) -> usize {
        self.model
            .sessions_in(project)
            .filter(|s| !s.archived)
            .count()
    }

    fn project(&self, project: Q<ProjectId>) -> Option<&ProjectView> {
        self.model.list.projects.iter().find(|p| p.id == project)
    }
}

/// Why a project with `live` unarchived sessions cannot be archived.
pub(crate) fn archive_blocked(live: usize) -> String {
    let noun = if live == 1 { "session" } else { "sessions" };
    format!("Archive or delete its {live} {noun} first")
}

/// The project's command environment in a few words, when there is one.
fn environment_status(project: &ProjectView) -> Option<(client_present::Wording, Tone)> {
    let summary = project.environment.as_ref()?;
    let tone = match summary.capture {
        CapturePhase::Failed => Tone::Danger,
        CapturePhase::Running => Tone::Info,
        _ if summary.active.is_some() => Tone::Success,
        _ => Tone::Neutral,
    };
    Some((client_present::environment_badge(summary)?, tone))
}

/// One registered project with its rename and archive controls.
pub(super) fn project_line<'a>(
    ctx: Ctx,
    app: &'a App,
    project: &'a ProjectView,
) -> Element<'a, Message> {
    let mut actions = Vec::new();
    if app.sink.is_some() && project.archived {
        actions.push(Action::new(
            "Unarchive",
            ActionKind::Secondary,
            ActionState::Enabled(msg(DialogMsg::Unarchive(project.id))),
        ));
    } else if app.sink.is_some() {
        let live = app.live_sessions(project.id);
        let archive = if live == 0 {
            ActionState::Enabled(msg(DialogMsg::Archive(project.id)))
        } else {
            ActionState::Disabled(
                client_present::Wording::label("This project has active sessions")
                    .with_detail(archive_blocked(live)),
            )
        };
        actions.push(Action::new(
            "Rename",
            ActionKind::Secondary,
            ActionState::Enabled(msg(DialogMsg::RenameStart(project.id))),
        ));
        actions.push(Action::new(
            "Environment",
            ActionKind::Secondary,
            ActionState::Enabled(msg(DialogMsg::Environment(project.id))),
        ));
        actions.push(Action::new("Archive", ActionKind::Ghost, archive));
    }
    let count = app.model.sessions_in(project.id).count();
    let mut row = ListRow::new(ctx, client_present::project_name(&project.name), actions)
        .meta(project.repo_path.clone())
        .badge(format!(
            "{count} {}",
            if count == 1 { "session" } else { "sessions" }
        ));
    if project.archived {
        row = row.status("Archived", ctx.pal.muted);
    } else if let Some((badge, tone)) = environment_status(project) {
        row = row.status(
            badge.headline(client_present::Case::Sentence),
            tone.color(ctx.pal),
        );
    }
    crate::app::layers::item_gate(
        row.into(),
        format!("project:{}:{}", project.id.master(), project.id.id()),
    )
}

pub(crate) fn rename_view<'a>(
    ctx: Ctx,
    edit: &'a crate::app::NameEdit<ProjectId>,
) -> Element<'a, Message> {
    let save = msg(DialogMsg::RenameSubmit);
    let name = Field::new(
        ctx,
        "Project name",
        "",
        &edit.name,
        FieldState::Editable(Box::new(|text| msg(DialogMsg::RenameInput(text)))),
    )
    .id(PROJECT_RENAME_ID)
    .on_submit(save.clone());
    Modal::new(
        ctx,
        "Rename project",
        ModalSize::Small,
        name,
        [
            Action::new("Save", ActionKind::Primary, ActionState::Enabled(save)),
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(msg(DialogMsg::RenameCancel)),
            ),
        ],
        None,
    )
    .into()
}
