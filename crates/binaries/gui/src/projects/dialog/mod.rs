//! The project management dialog: registered projects and the register form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::re_exports::MasterId;
use client_state::view::{Mutation, ProjectView};
use iced::widget::{
    Space, button, column, container, mouse_area, pick_list, row, scrollable, text, text_input,
};
use iced::{Center, Color, Element, Fill, mouse};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::model::{MasterRow, Model};
use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD};

use super::state::CatalogMsg;

const PANEL_W: f32 = 520.0;

/// Register form state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Dialog {
    /// The master to register on; `None` picks the only one.
    pub(crate) master: Option<MasterId>,
    /// Project name.
    pub(crate) name: String,
    /// Master-local repository path.
    pub(crate) path: String,
    /// Default branch; empty means detect.
    pub(crate) branch: String,
    /// The last outcome shown under the form.
    pub(crate) note: Option<String>,
}

/// Dialog events.
#[derive(Clone, Debug)]
pub(crate) enum DialogMsg {
    Open,
    Close,
    Master(MasterChoice),
    Name(String),
    Path(String),
    Branch(String),
    Register,
}

/// A master picker entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MasterChoice(pub(crate) MasterId, pub(crate) String);

impl fmt::Display for MasterChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.1)
    }
}

impl Dialog {
    /// The master a registration goes to.
    pub(crate) fn target(&self, model: &Model) -> Option<MasterId> {
        self.master.or(match model.masters.as_slice() {
            [only] => Some(only.id),
            _ => None,
        })
    }

    /// The registration the form describes, when it is complete.
    pub(crate) fn mutation(&self, model: &Model) -> Option<Mutation> {
        let master = self.target(model)?;
        let name = self.name.trim();
        let path = self.path.trim();
        if name.is_empty() || path.is_empty() {
            return None;
        }
        let branch = self.branch.trim();
        Some(Mutation::RegisterProject {
            master,
            name: name.to_owned(),
            repo_path: path.to_owned(),
            default_branch: (!branch.is_empty()).then(|| branch.to_owned()),
        })
    }
}

fn msg(m: DialogMsg) -> Message {
    Message::Catalog(CatalogMsg::Dialog(m))
}

fn project_line<'a>(l: Look, app: &'a App, project: &'a ProjectView) -> Element<'a, Message> {
    let p = l.pal;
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
    head = head.push(Space::new().width(Fill)).push(l.label(
        format!("{sessions} sessions"),
        11.0,
        p.faint,
    ));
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

fn input<'a>(
    l: Look,
    hint: &'a str,
    value: &'a str,
    on: fn(String) -> DialogMsg,
) -> Element<'a, Message> {
    text_input(hint, value)
        .on_input(move |s| msg(on(s)))
        .on_submit(msg(DialogMsg::Register))
        .size(l.ui(13.0))
        .padding([6, 10])
        .style(theme::field(l.pal))
        .into()
}

fn form<'a>(app: &'a App, l: Look, dialog: &'a Dialog) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![
        l.label("REGISTER A REPOSITORY", 11.0, p.faint)
            .font(SEMIBOLD)
    ]
    .spacing(8);
    if app.model.masters.len() > 1 {
        let masters: Vec<MasterChoice> = app
            .model
            .masters
            .iter()
            .map(|m: &MasterRow| MasterChoice(m.id, m.label.clone()))
            .collect();
        let selected = dialog
            .master
            .and_then(|id| masters.iter().find(|m| m.0 == id).cloned());
        col = col.push(
            pick_list(masters, selected, |m| msg(DialogMsg::Master(m)))
                .placeholder("Master")
                .text_size(l.ui(13.0))
                .width(Fill),
        );
    }
    col = col
        .push(input(l, "Name", &dialog.name, DialogMsg::Name))
        .push(input(
            l,
            "Absolute repository path on the master",
            &dialog.path,
            DialogMsg::Path,
        ))
        .push(input(
            l,
            "Default branch (detected when empty)",
            &dialog.branch,
            DialogMsg::Branch,
        ));
    let ready = app.sink.is_some() && dialog.mutation(&app.model).is_some();
    let register = button(l.label("Register", 12.5, if ready { p.text } else { p.faint }))
        .padding([5, 12])
        .style(theme::outline(p))
        .on_press_maybe(ready.then(|| msg(DialogMsg::Register)));
    let mut foot = row![].spacing(8).align_y(Center);
    if let Some(note) = &dialog.note {
        foot = foot.push(l.label(note.as_str(), 12.0, p.muted));
    }
    foot = foot.push(Space::new().width(Fill)).push(register);
    col.push(foot).into()
}

/// The dialog over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Option<Element<'a, Message>> {
    let dialog = app.catalog.dialog.as_ref()?;
    let p = l.pal;
    let header = row![
        l.label("Projects", 15.0, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        l.icon_btn(Icon::X, 14.0, false, msg(DialogMsg::Close)),
    ]
    .align_y(Center);
    let multi = app.model.masters.len() > 1;
    let mut list = column![].spacing(2);
    for master in &app.model.masters {
        let projects: Vec<&ProjectView> = app
            .model
            .list
            .projects
            .iter()
            .filter(|project| project.id.master() == master.id)
            .collect();
        if multi {
            list = list.push(l.label(master.label.as_str(), 11.5, p.faint).font(SEMIBOLD));
        }
        if projects.is_empty() {
            list = list.push(l.label("No projects yet", 12.0, p.faint));
        }
        for project in projects {
            list = list.push(project_line(l, app, project));
        }
    }
    let content = column![
        header,
        container(scrollable(list).style(theme::scrollbar(p))).max_height(280),
        container(Space::new())
            .width(Fill)
            .height(1)
            .style(theme::flat(p.border)),
        form(app, l, dialog),
    ]
    .spacing(14);
    let panel = container(content)
        .padding(20)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(p.surface.into()),
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: 14.0.into(),
            },
            ..Default::default()
        });
    // Presses on the panel must not reach the scrim.
    let panel = mouse_area(panel).on_press(Message::Noop);
    let dim = Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.5 } else { 0.28 });
    let layer = container(container(panel).max_width(PANEL_W).width(Fill))
        .width(Fill)
        .height(Fill)
        .align_x(Center)
        .align_y(Center)
        .padding(16)
        .style(theme::flat(dim));
    Some(
        mouse_area(layer)
            .on_press(msg(DialogMsg::Close))
            .interaction(mouse::Interaction::Idle)
            .into(),
    )
}
