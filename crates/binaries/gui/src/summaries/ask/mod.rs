//! What asks for a summary: the button, and the note that older messages are left out.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::{column, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Availability, CommandId, Message};
use crate::icons::{Icon, icon};
use crate::theme::{IconSize, Type};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Spacing, para};

/// Says above the composer that the model no longer reads the oldest messages.
pub(crate) fn left_out<'a>(app: &App, l: Ctx) -> Option<Element<'a, Message>> {
    let view = app.active.and_then(|id| app.model.transcript(id))?;
    let (usage, _) = view.context_usage()?;
    usage.reads_from?;
    // The marker of the running summary says the rest.
    if view.summaries.running().is_some() {
        return None;
    }
    let p = l.pal;
    let text = row![
        icon(Icon::Alert, l.icon_size(IconSize::Sm), p.amber),
        para(l, client_present::context_left_out(), Type::Small, p.text).width(Fill),
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center);
    let ask = summarise_button(app).view(l);
    Some(
        column![text, ask]
            .spacing(l.space(Spacing::Xs))
            .width(Fill)
            .into(),
    )
}

/// The labelled button that asks for a summary now.
pub(crate) fn summarise_button(app: &App) -> Action {
    let press = match app.command(CommandId::Summarise).availability {
        Availability::Ready => ActionState::Enabled(CommandId::Summarise.press()),
        Availability::Disabled(why) => ActionState::Disabled(Wording::label(why)),
    };
    Action::new(
        client_present::summarise_label(),
        ActionKind::Secondary,
        press,
    )
    .icon(Icon::Fold)
}
