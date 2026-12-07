//! Sidebar headings: section labels, the projects header, master and project heads.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, container, row};
use iced::{Center, Color, Element, Fill};

use crate::anim::chevron;
use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::model::MasterRow;
use crate::projects::{CatalogMsg, DialogMsg, ProjectGroup};
use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD, pad};

pub(super) fn section<'a>(l: Look, name: &'a str) -> Element<'a, Message> {
    container(l.label(name, 11.0, l.pal.faint).font(SEMIBOLD))
        .padding([6, 10])
        .into()
}

pub(super) fn project_head<'a>(
    app: &'a App,
    l: Look,
    group: &ProjectGroup<'a>,
    open: bool,
) -> Element<'a, Message> {
    let p = l.pal;
    let proj = group.project;
    let mut head = row![
        chevron(13.0, p.faint, open, l.reduce),
        icon(Icon::Folder, 14.0, p.muted),
        l.label(proj.name.as_str(), 13.0, p.text).font(MEDIUM),
    ]
    .spacing(7)
    .align_y(Center);
    if proj.archived {
        head = head.push(l.label("archived", 10.5, p.faint));
    }
    head = head.push(Space::new().width(Fill)).push(l.label(
        group.sessions.len().to_string(),
        11.0,
        p.faint,
    ));
    let toggle = button(head)
        .width(Fill)
        .padding([5, 4])
        .style(theme::nav(p, false))
        .on_press(Message::ToggleProject(proj.id));
    let mut line = row![l.fx(toggle, Color::TRANSPARENT, p.hover, theme::R_MD)]
        .spacing(2)
        .align_y(Center);
    if app.sink.is_some() && !proj.archived {
        let add = l.icon_btn(
            Icon::Plus,
            12.0,
            false,
            Message::Catalog(CatalogMsg::NewSession(proj.id)),
        );
        line = line.push(l.tip(
            add,
            "New session",
            None,
            iced::widget::tooltip::Position::Right,
        ));
    }
    line.into()
}

pub(super) fn master_head<'a>(l: Look, m: &'a MasterRow) -> Element<'a, Message> {
    let p = l.pal;
    let (color, pulse) = super::masters::phase_tone(p, m.phase);
    row![
        container(l.status_dot(color, 6.0, pulse))
            .width(12)
            .center_x(12),
        l.label(m.label.as_str(), 12.0, p.muted).font(SEMIBOLD),
        Space::new().width(Fill),
        l.label(crate::model::master_status(m), 10.5, p.faint),
    ]
    .spacing(6)
    .align_y(Center)
    .padding(pad(8.0, 10.0, 2.0, 4.0))
    .into()
}

pub(super) fn projects_head<'a>(app: &'a App, l: Look, searching: bool) -> Element<'a, Message> {
    use iced::widget::tooltip::Position::Bottom;
    let archived = app.catalog.show_archived;
    let show = l.icon_btn(
        Icon::Eye,
        12.0,
        archived,
        Message::Catalog(CatalogMsg::ShowArchived(!archived)),
    );
    let manage = l.icon_btn(
        Icon::Plus,
        12.0,
        false,
        Message::Catalog(CatalogMsg::Dialog(DialogMsg::Open)),
    );
    let tip = if archived {
        "Hide archived"
    } else {
        "Show archived"
    };
    row![
        section(l, if searching { "RESULTS" } else { "PROJECTS" }),
        Space::new().width(Fill),
        l.tip(show, tip, None, Bottom),
        l.tip(manage, "Manage projects", None, Bottom),
    ]
    .spacing(2)
    .align_y(Center)
    .into()
}
