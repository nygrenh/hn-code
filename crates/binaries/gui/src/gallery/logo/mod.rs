//! The prompt logo under review: fire what the app would, or force one variant.
use crate::prelude::*;

use client_logo::{Cells, Moment, Motion, variants};
use iced::widget::{column, container};
use iced::{Element, Fill};

use crate::app::Message;
use crate::logo::LogoMsg;
use crate::theme::{self, Radius, Type};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Logo, Spacing};

use super::{group, strip};

pub(crate) use lab::{Fire, Lab, LabMsg};

mod lab;

const FIRES: [(Fire, &str); 15] = [
    (Fire::Launch, "Launch"),
    (Fire::Work, "Work starts"),
    (Fire::Done, "Work done"),
    (Fire::Ask, "Ask"),
    (Fire::Yes, "Answer yes"),
    (Fire::No, "Answer no"),
    (Fire::Fail, "Fail"),
    (Fire::Interrupt, "Interrupt"),
    (Fire::Root, "Root on/off"),
    (Fire::Plan, "Plan on/off"),
    (Fire::ReadOnly, "Read-only on/off"),
    (Fire::NewSession, "New session"),
    (Fire::Theme, "Theme"),
    (Fire::Connection, "Disconnect/reconnect"),
    (Fire::StopMaster, "Stop master"),
];

const WIDTHS: [Cells; 4] = [
    Cells::SIDEBAR,
    Cells::new(20),
    Cells::new(16),
    Cells::COLLAPSED,
];

/// The lab's section of the gallery page.
pub(crate) fn view<'a>(lab: &'a Lab, ctx: Ctx) -> Element<'a, Message> {
    let show = lab.show();
    let preview = |large: bool| {
        let logo = Logo::new(ctx, show.clone(), lab.epoch)
            .cells(lab.viewing.cells)
            .on_wake(message(LabMsg::Wake));
        let logo = if large { logo.large(ctx) } else { logo };
        container(logo)
            .padding(ctx.space(Spacing::Md))
            .style(theme::bordered(
                ctx.pal,
                ctx.pal.sidebar,
                ctx.radius(Radius::Md),
            ))
    };
    let widths = WIDTHS.map(|cells| {
        button(
            ctx,
            format!("W {}", cells.get()),
            LabMsg::Width(cells),
            lab.viewing.cells == cells,
        )
    });
    let reduced = lab.viewing.motion == Motion::Reduced;
    let motion = button(
        ctx,
        "Reduce motion",
        LabMsg::Motion(if reduced {
            Motion::Full
        } else {
            Motion::Reduced
        }),
        reduced,
    );
    let fires = FIRES.map(|(fire, name)| button(ctx, name, LabMsg::Fire(fire), false));
    let moments = Moment::ALL.into_iter().filter_map(|moment| {
        let forced: Vec<_> = variants()
            .filter(|info| info.moment == moment)
            .map(|info| button(ctx, info.id.name(), LabMsg::Force(info.id), false))
            .collect();
        (!forced.is_empty()).then(|| {
            column![
                ctx.label(moment.name(), Type::Caption, ctx.pal.muted),
                strip(ctx, forced),
            ]
            .spacing(ctx.space(Spacing::Xxs))
            .width(Fill)
            .into()
        })
    });
    let items = [
        strip(ctx, [preview(false).into(), preview(true).into()]),
        strip(ctx, widths.into_iter().chain([motion])),
        strip(ctx, fires),
    ];
    group(ctx, "Prompt logo", items.into_iter().chain(moments))
}

fn message(lab: LabMsg) -> Message {
    Message::Logo(LogoMsg::Lab(lab))
}

fn button<'a>(
    ctx: Ctx,
    name: impl Into<String>,
    msg: LabMsg,
    selected: bool,
) -> Element<'a, Message> {
    let state = ActionState::Enabled(self::message(msg));
    Action::new(name.into(), ActionKind::Secondary, state)
        .selected(selected)
        .view(ctx)
}
