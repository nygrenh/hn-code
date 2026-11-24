//! Project rename, archive and unarchive from the project dialog.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::ProjectId;
use client_state::view::{Mutation, ProjectView, Q};
use iced::widget::{Space, button, column, operation, row, text, text_input};
use iced::{Center, Color, Element, Fill, Task};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM};

use super::dialog::{Dialog, DialogMsg};
use super::state::{CatalogMsg, Tracked};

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
        let Some(dialog) = &mut self.catalog.dialog else {
            return Task::none();
        };
        dialog.rename = Some((project, name));
        operation::focus(PROJECT_RENAME_ID)
    }

    /// Sends the rename against the revision shown; an empty or unchanged name
    /// sends nothing.
    pub(super) fn project_rename_submit(&mut self) {
        let Some((project, name)) = self
            .catalog
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.rename.take())
        else {
            return;
        };
        let name = name.trim().to_owned();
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
            default_branch: None,
        };
        self.catalog_submit(
            client_state::view::Intent::Mutate(update),
            Tracked::RenameProject(project),
        );
    }

    /// Archives `project`. The master refuses while it has unarchived
    /// sessions, so that is refused here first.
    pub(super) fn project_archive(&mut self, project: Q<ProjectId>) {
        let live = self.live_sessions(project);
        if live > 0 {
            if let Some(dialog) = &mut self.catalog.dialog {
                dialog.note = Some(archive_blocked(live));
            }
            return;
        }
        self.catalog_submit(
            client_state::view::Intent::Mutate(Mutation::ArchiveProject { project }),
            Tracked::ArchiveProject(project),
        );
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

/// Why Archive is disabled.
const ARCHIVE_TIP: &str = "Archive or delete its sessions first";

/// Why a project with `live` unarchived sessions cannot be archived.
pub(crate) fn archive_blocked(live: usize) -> String {
    let noun = if live == 1 { "session" } else { "sessions" };
    format!("Archive or delete its {live} {noun} first")
}

/// A small text action; disabled without a message.
fn action<'a>(l: Look, label: &'a str, m: Option<Message>) -> Element<'a, Message> {
    let p = l.pal;
    let color = if m.is_some() { p.muted } else { p.faint };
    let b = button(l.label(label, 11.5, color))
        .padding([2, 7])
        .style(theme::ghost(p, false, theme::R_SM))
        .on_press_maybe(m);
    l.fx(b, Color::TRANSPARENT, p.hover, theme::R_SM)
}

fn rename_field<'a>(l: Look, value: &'a str) -> Element<'a, Message> {
    let field = text_input("Project name", value)
        .id(PROJECT_RENAME_ID)
        .on_input(|s| msg(DialogMsg::RenameInput(s)))
        .on_submit(msg(DialogMsg::RenameSubmit))
        .size(l.ui(13.0))
        .padding([4, 8])
        .style(theme::field(l.pal));
    row![
        field,
        l.icon_btn(Icon::Check, 13.0, false, msg(DialogMsg::RenameSubmit)),
        l.icon_btn(Icon::X, 13.0, false, msg(DialogMsg::RenameCancel)),
    ]
    .spacing(4)
    .align_y(Center)
    .into()
}

/// One registered project with its rename, archive or unarchive actions.
pub(super) fn project_line<'a>(
    l: Look,
    app: &'a App,
    dialog: &'a Dialog,
    project: &'a ProjectView,
) -> Element<'a, Message> {
    let p = l.pal;
    let renaming = dialog
        .rename
        .as_ref()
        .filter(|(id, _)| *id == project.id)
        .map(|(_, value)| value.as_str());
    let head: Element<'a, Message> = if let Some(value) = renaming {
        rename_field(l, value)
    } else {
        let sessions = app.model.sessions_in(project.id).count();
        let mut head = row![
            icon(Icon::Folder, 14.0, p.muted),
            l.label(project.name.as_str(), 13.0, p.text).font(MEDIUM),
        ]
        .spacing(7)
        .align_y(Center);
        if project.archived {
            head = head.push(l.label("archived", 11.0, p.faint));
        }
        head = head.push(Space::new().width(Fill));
        if app.sink.is_some() && project.archived {
            let unarchive = msg(DialogMsg::Unarchive(project.id));
            head = head.push(action(l, "Unarchive", Some(unarchive)));
        }
        if app.sink.is_some() && !project.archived {
            let live = app.live_sessions(project.id);
            let archive = action(
                l,
                "Archive",
                (live == 0).then(|| msg(DialogMsg::Archive(project.id))),
            );
            let archive = if live == 0 {
                archive
            } else {
                l.tip(
                    archive,
                    ARCHIVE_TIP,
                    None,
                    iced::widget::tooltip::Position::Bottom,
                )
            };
            head = head
                .push(action(
                    l,
                    "Rename",
                    Some(msg(DialogMsg::RenameStart(project.id))),
                ))
                .push(archive);
        }
        head.push(l.label(format!("{sessions} sessions"), 11.0, p.faint))
            .into()
    };
    let path = l
        .mono(project.repo_path.as_str(), 11.5, p.muted)
        .wrapping(text::Wrapping::None);
    let branch = l.mono(project.default_branch.as_str(), 11.0, p.faint);
    column![
        head,
        row![path, Space::new().width(Fill), branch].spacing(8)
    ]
    .spacing(3)
    .padding([6, 4])
    .into()
}
