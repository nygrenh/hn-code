//! Project management list and entry point for the Add Project form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::ProjectView;
use iced::Element;
use iced::widget::column;

use super::DialogMsg;
use crate::app::{App, Message};
use crate::projects::CatalogMsg;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Modal, ModalSize, SEMIBOLD};

/// The dialog over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Option<Element<'a, Message>> {
    let dialog = app.layers.dialog()?;
    let p = l.pal;
    let multi = app.model.masters.len() > 1;
    let mut list = column![].spacing(l.space(Spacing::Xxs));
    for master in &app.model.masters {
        let projects: Vec<&ProjectView> = app
            .model
            .list
            .projects
            .iter()
            .filter(|project| project.id.master() == master.id)
            .collect();
        if multi {
            list = list.push(
                l.label(master.label.as_str(), Type::Caption, p.faint)
                    .font(SEMIBOLD),
            );
        }
        if projects.is_empty() {
            list = list.push(l.label("No projects yet", Type::Small, p.faint));
        }
        for project in projects {
            list = list.push(super::super::manage::project_line(l, app, project));
        }
    }
    if let Some(note) = &dialog.note {
        list = list.push(crate::ui::para(
            l,
            crate::errors::wording_text(note.wording()),
            Type::Small,
            p.text,
        ));
    }
    let add = Action::new(
        "Add project",
        ActionKind::Primary,
        ActionState::Enabled(Message::Catalog(CatalogMsg::Dialog(DialogMsg::AddProject))),
    );
    Some(
        Modal::new(
            l,
            "Projects",
            ModalSize::Large,
            list,
            [add],
            Some(Message::DismissLayer),
        )
        .into(),
    )
}
