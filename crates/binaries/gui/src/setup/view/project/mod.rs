//! The project row of Setup.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Case;
use iced::widget::{container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{self, IconSize, Radius, Type};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Spacing, para};

use super::super::{Setup, SetupMsg};
use super::msg;

pub(super) fn view<'a>(ctx: Ctx, setup: &Setup) -> Element<'a, Message> {
    let p = ctx.pal;
    let shown: Element<'a, Message> = match &setup.folder {
        Some(folder) => row![
            para(
                ctx,
                crate::folder_pick::shorten(std::path::Path::new(&folder.path)),
                Type::Body,
                p.text
            )
            .width(Fill),
            para(
                ctx,
                client_present::folder_fact(folder.head.as_deref()),
                Type::Small,
                p.muted
            ),
        ]
        .spacing(ctx.space(Spacing::Md))
        .align_y(Center)
        .into(),
        None => para(
            ctx,
            client_present::folder_problem(&client_present::FolderProblem::Empty)
                .headline(Case::Sentence),
            Type::Body,
            p.muted,
        )
        .into(),
    };
    let field = container(
        row![
            icon(Icon::Folder, ctx.icon_size(IconSize::Md), p.muted),
            shown
        ]
        .spacing(ctx.space(Spacing::Md))
        .align_y(Center),
    )
    .padding([ctx.space(Spacing::Sm), ctx.space(Spacing::Md)])
    .width(Fill)
    .style(theme::card(p, ctx.radius(Radius::Md)));
    row![
        field,
        Action::new(
            "Choose project",
            ActionKind::Secondary,
            ActionState::Enabled(msg(SetupMsg::Browse)),
        )
        .view(ctx),
    ]
    .spacing(ctx.space(Spacing::Md))
    .align_y(Center)
    .into()
}
