//! The form of a model server.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Case;
use client_state::view::QueueOrder;
use iced::Element;
use iced::widget::column;

use crate::app::{LayerId, Message, Severity};
use crate::form::Validate;
use crate::theme::Type;
use crate::ui::{
    ActionState, ChoiceRow, Ctx, Field, FieldState, Mark, ModalSize, Problem, Spacing, para,
};
use crate::wizard::field;

use super::{ServerField, ServerForm, ServerMsg};

const fn msg(message: ServerMsg) -> Message {
    Message::ModelServer(message)
}

fn input<'a>(ctx: Ctx, hint: &'a str, value: &'a str, on: fn(String) -> ServerMsg) -> Field<'a> {
    let state = FieldState::Editable(Box::new(move |typed| msg(on(typed))));
    Field::new(ctx, hint, hint, value, state).quiet()
}

fn orders(ctx: Ctx, chosen: QueueOrder) -> Element<'static, Message> {
    column(
        [QueueOrder::ToEnd, QueueOrder::TakeTurns]
            .into_iter()
            .map(|order| {
                let wording = client_present::queue_order(order);
                let press = ActionState::Enabled(msg(ServerMsg::Order(order)));
                let row = ChoiceRow::new(
                    wording.headline(Case::Sentence),
                    Mark::Tick(order == chosen),
                    press,
                );
                match wording.detail {
                    Some(detail) => row.detail(detail.into_owned()),
                    None => row,
                }
                .view(ctx)
            }),
    )
    .spacing(ctx.space(Spacing::Xxs))
    .into()
}

pub(crate) fn view(ctx: Ctx, owner: LayerId, form: &ServerForm) -> Element<'_, Message> {
    let issues = if form.checked {
        form.values.validate()
    } else {
        Vec::new()
    };
    let error = |field, text: &str| {
        issues
            .iter()
            .any(|issue| issue.field == field)
            .then(|| text.to_owned())
    };
    let mut body = column![
        para(
            ctx,
            "All sessions and model profiles that use this server wait in one queue.",
            Type::Small,
            ctx.pal.muted,
        ),
        field(
            ctx,
            "Requests at once",
            Some("The others wait. Leave empty for no limit."),
            error(
                ServerField::Requests,
                "Enter a whole number from 1 to 65535, or nothing",
            ),
            input(
                ctx,
                "No limit",
                &form.values.requests,
                ServerMsg::Requests
            ),
        ),
        field(
            ctx,
            "Who goes next",
            None::<String>,
            None,
            orders(ctx, form.values.order),
        ),
        field(
            ctx,
            "Longest wait for the first word, in seconds",
            Some("Counts from when the server gets the request. A local server can need long to read a long conversation."),
            error(
                ServerField::FirstToken,
                "Enter a whole number of seconds, at least 1",
            ),
            input(
                ctx,
                "Seconds",
                &form.values.first_token,
                ServerMsg::FirstToken
            ),
        ),
    ]
    .spacing(ctx.space(Spacing::Lg));
    if let Some(failure) = &form.failure {
        let cause = client_present::failure(failure, None);
        body = body.push(
            Problem::new(Severity::Error, "The settings could not be saved")
                .body(cause.headline.into_owned())
                .view(ctx),
        );
    }
    let save = if form.busy() {
        ActionState::Pending
    } else {
        ActionState::Enabled(msg(ServerMsg::Save))
    };
    crate::form::modal(
        ctx,
        owner,
        form.address.as_str(),
        ModalSize::Medium,
        crate::wizard::anchored(body),
        save,
    )
}
