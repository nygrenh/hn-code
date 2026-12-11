//! The dialog overlay: registered projects per master over the register form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::ProjectView;
use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::ui::{Ctx, Modal, ModalSize, SEMIBOLD};

mod form;

/// The dialog over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Option<Element<'a, Message>> {
    let dialog = app.layers.dialog()?;
    let p = l.pal;
    let multi = app.model.masters.len() > 1;
    let mut list = column![].spacing(Spacing::Xs.pixels());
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
            list = list.push(super::super::manage::project_line(l, app, project));
        }
    }
    let body = column![list, form::form(app, l, dialog)].spacing(Spacing::Md.pixels());
    Some(
        Modal::new(
            l,
            "Projects",
            ModalSize::Large,
            body,
            [],
            Some(Message::DismissLayer),
        )
        .into(),
    )
}
