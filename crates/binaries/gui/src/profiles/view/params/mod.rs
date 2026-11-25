//! Limits and reasoning fields.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{checkbox, column, pick_list, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::ui::Look;

use super::super::params::efforts;
use super::super::{ParamsMsg, ProfileForm, ProfilesMsg, ReasoningMode};
use super::form::{caption, input};
use super::msg;

fn pm(m: ParamsMsg) -> Message {
    msg(ProfilesMsg::Params(m))
}

pub(super) fn section<'a>(l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let d = &form.params;
    let limits = row![
        input(l, "Context window (tokens)", &d.context_window, |s| {
            ProfilesMsg::Params(ParamsMsg::ContextWindow(s))
        }),
        input(l, "Max output (tokens)", &d.max_output, |s| {
            ProfilesMsg::Params(ParamsMsg::MaxOutput(s))
        }),
    ]
    .spacing(8);
    let mut reasoning = row![
        pick_list(ReasoningMode::choices(form.kind), Some(d.mode), |m| pm(
            ParamsMsg::Mode(m)
        ))
        .text_size(l.ui(13.0))
        .width(Fill)
    ]
    .spacing(8)
    .align_y(Center);
    match d.mode {
        ReasoningMode::Effort => {
            reasoning = reasoning.push(
                pick_list(efforts(form.kind), Some(d.effort), |e| {
                    pm(ParamsMsg::Effort(e))
                })
                .text_size(l.ui(13.0))
                .width(Fill),
            );
        }
        ReasoningMode::Budget => {
            reasoning = reasoning.push(input(l, "Budget (tokens)", &d.budget, |s| {
                ProfilesMsg::Params(ParamsMsg::Budget(s))
            }));
        }
        ReasoningMode::Default | ReasoningMode::Off => {}
    }
    let mut col = column![
        caption(l, "LIMITS"),
        limits,
        caption(l, "REASONING"),
        reasoning
    ]
    .spacing(8);
    if form.is_openrouter() {
        col = col.push(
            checkbox(d.hidden)
                .label("Hide reasoning text")
                .text_size(l.ui(12.5))
                .on_toggle(|on| pm(ParamsMsg::Hidden(on))),
        );
    }
    col.into()
}
