//! The dialog overlay: registered projects per master over the register form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::ProjectView;
use iced::widget::{Space, column, container, mouse_area, row, scrollable};
use iced::{Center, Color, Element, Fill, mouse};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{Look, SEMIBOLD};

use super::super::state::CatalogMsg;
use super::DialogMsg;

mod form;

const PANEL_W: f32 = 520.0;

fn msg(m: DialogMsg) -> Message {
    Message::Catalog(CatalogMsg::Dialog(m))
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
            list = list.push(super::super::manage::project_line(l, app, dialog, project));
        }
    }
    let content = column![
        header,
        container(scrollable(list).style(theme::scrollbar(p))).max_height(280),
        container(Space::new())
            .width(Fill)
            .height(1)
            .style(theme::flat(p.border)),
        form::form(app, l, dialog),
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
