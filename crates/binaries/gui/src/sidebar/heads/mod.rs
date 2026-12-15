//! Sidebar headings: section labels, the projects header, master and project heads.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::IconSize;

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use iced::widget::{Space, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::model::MasterRow;
use crate::projects::{CatalogMsg, DialogMsg, ProjectGroup};
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Line, SEMIBOLD, Tip, icon_button, pad,
};

pub(super) fn section<'a>(l: Ctx, name: &'a str) -> Element<'a, Message> {
    container(l.label(name, Type::Caption, l.pal.faint).font(SEMIBOLD))
        .padding([l.space(Spacing::Sm), l.space(Spacing::Md)])
        .into()
}

pub(super) fn project_head<'a>(
    app: &'a App,
    l: Ctx,
    group: &ProjectGroup<'a>,
    open: bool,
) -> Element<'a, Message> {
    let proj = group.project;
    let width = if open { "Collapse" } else { "Expand" };
    let title = client_present::project_name(&proj.name);
    let label = format!("{title} · {}", group.sessions.len());
    let toggle = Action::new(
        label,
        ActionKind::Ghost,
        ActionState::Enabled(Message::ToggleProject(proj.id)),
    )
    .icon(Icon::Folder)
    .tip(Tip::new(format!("{width} {title}")))
    .width(Fill)
    .view(l);
    let add = (app.sink.is_some() && !proj.archived).then(|| {
        icon_button(
            l,
            Icon::Plus,
            Tip::new("New session in this project"),
            Message::Catalog(CatalogMsg::NewSession(proj.id)),
        )
    });
    crate::app::layers::item_gate(
        row![toggle].push(add).align_y(Center).into(),
        format!("project-group:{}:{}", proj.id.master(), proj.id.id()),
    )
}

pub(super) fn master_head<'a>(l: Ctx, m: &'a MasterRow) -> Element<'a, Message> {
    let p = l.pal;
    let (color, pulse) = super::masters::phase_tone(p, m.phase);
    row![
        container(l.status_dot(color, Control::Dot, pulse))
            .width(l.icon_size(IconSize::Xs))
            .center_x(l.icon_size(IconSize::Xs)),
        l.label(m.label.as_str(), Type::Small, p.muted)
            .font(SEMIBOLD),
        Space::new().width(Fill),
        l.label(crate::model::master_status(m), Type::Micro, p.faint),
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center)
    .padding(pad(
        l.space(Spacing::Sm),
        l.space(Spacing::Md),
        l.space(Spacing::Xxs),
        l.space(Spacing::Sm),
    ))
    .into()
}

pub(super) fn projects_head<'a>(app: &'a App, l: Ctx, searching: bool) -> Element<'a, Message> {
    let archived = app.catalog.show_archived;
    let label = if archived {
        "Hide archived"
    } else {
        "Show archived"
    };
    ActionBar::new(
        l,
        Line::new(l, if searching { "Results" } else { "Projects" }),
        [
            Action::icon_only(
                Icon::Eye,
                Tip::new(label),
                ActionKind::Ghost,
                ActionState::Enabled(Message::Catalog(CatalogMsg::ShowArchived(!archived))),
            )
            .selected(archived),
            Action::icon_only(
                Icon::Plus,
                Tip::new("Manage projects"),
                ActionKind::Ghost,
                ActionState::Enabled(Message::Catalog(CatalogMsg::Dialog(DialogMsg::Open))),
            ),
        ],
    )
    .into()
}
