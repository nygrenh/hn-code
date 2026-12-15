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

pub(super) fn project_head<'a>(
    app: &'a App,
    l: Ctx,
    group: &ProjectGroup<'a>,
    open: bool,
) -> Element<'a, Message> {
    let proj = group.project;
    let width = if open { "Collapse" } else { "Expand" };
    let title = client_present::project_name(&proj.name);
    let toggle = Action::new(
        title.to_string(),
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
