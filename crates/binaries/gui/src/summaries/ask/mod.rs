//! The button that asks for a summary.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;

use crate::app::{App, Availability, CommandId, Message};
use crate::icons::Icon;
use crate::ui::{Action, ActionKind, ActionState};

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
