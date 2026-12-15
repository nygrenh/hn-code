//! The model card of Setup: the server that was found, or a service.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Case;
use client_state::view::LocalModelListStatus;
use iced::widget::{column, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::theme::{Control, Type};
use crate::ui::{
    Action, ActionKind, ActionState, Callout, ChoiceRow, Ctx, Field, FieldState, Mark, Spacing,
    Tone, para,
};

use super::super::detect::finding_of;
use super::super::{Detect, FoundState, KeyCheck, Setup, SetupMsg, Source};
use super::{Props, card, msg};

pub(super) fn view<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let setup = props.setup;
    match (&setup.source, &setup.detect) {
        (Source::Found, Detect::Idle | Detect::Scanning { .. }) => card(
            ctx,
            para(
                ctx,
                format!(
                    "{}…",
                    client_present::looking_for_server(props.here).headline(Case::Sentence)
                ),
                Type::Body,
                ctx.pal.muted,
            ),
        ),
        (Source::Found, Detect::Found { url, state }) => found(ctx, props, url, state),
        (Source::Found, Detect::NotFound) => super::service::view(ctx, props, true),
        (Source::Service(_), detect) => {
            super::service::view(ctx, props, !matches!(detect, Detect::Found { .. }))
        }
    }
}

fn found<'a>(ctx: Ctx, props: &Props<'a>, url: &str, state: &FoundState) -> Element<'a, Message> {
    let p = ctx.pal;
    let setup = props.setup;
    let said = client_present::local_server(&finding_of(url, state));
    let name = super::super::detect::server_name(url);
    let title = row![
        ctx.status_dot(p.green, Control::Dot, false),
        para(ctx, said.headline.clone().into_owned(), Type::Body, p.text).width(Fill),
        Action::new(
            client_present::use_something_else().headline(Case::Sentence),
            ActionKind::Ghost,
            ActionState::Enabled(msg(SetupMsg::UseService(
                client_state::view::ProviderKind::OpenRouter
            ))),
        )
        .view(ctx),
    ]
    .spacing(ctx.space(Spacing::Sm))
    .align_y(Center);
    let mut body = column![title].spacing(ctx.space(Spacing::Md));
    if let Some(detail) = said.detail {
        body = body.push(para(
            ctx,
            format!("{name} · {detail}"),
            Type::Small,
            p.muted,
        ));
    }
    match state {
        FoundState::NeedsKey(check) => {
            let checking = matches!(check, KeyCheck::Checking(_));
            body = body
                .push(super::service::key_row(
                    ctx,
                    setup,
                    "API key",
                    Some(msg(SetupMsg::CheckKey)),
                ))
                .push(
                    row![
                        Action::new(
                            "Connect",
                            ActionKind::Secondary,
                            if checking {
                                ActionState::Pending
                            } else if setup.key.is_blank() {
                                ActionState::Disabled(client_present::checking_key())
                            } else {
                                ActionState::Enabled(msg(SetupMsg::CheckKey))
                            },
                        )
                        .view(ctx)
                    ]
                    .spacing(ctx.space(Spacing::Sm)),
                );
            if let KeyCheck::Refused(status) = check {
                let wording = if *status == LocalModelListStatus::AuthenticationFailed {
                    client_present::key_refused()
                } else {
                    client_present::local_model_list_status(*status)
                };
                body = body.push(para(ctx, wording.headline.into_owned(), Type::Small, p.red));
            }
        }
        FoundState::Listed {
            models,
            chosen,
            open,
        } => {
            let model = models.get(*chosen).map_or("", |model| model.id.as_str());
            let mut note = Callout::new(
                Tone::Success,
                client_present::model_connected(model).headline(Case::Sentence),
            )
            .icon(crate::icons::Icon::Check);
            if models.len() > 1 {
                note = note.actions([Action::new(
                    client_present::change_model().headline(Case::Sentence),
                    ActionKind::Ghost,
                    ActionState::Enabled(msg(SetupMsg::Models(!open))),
                )]);
            }
            body = body.push(note.view(ctx));
            if *open {
                body = body.push(
                    column(models.iter().enumerate().map(|(index, entry)| {
                        let mut row = ChoiceRow::new(
                            entry.id.clone(),
                            Mark::Tick(index == *chosen),
                            ActionState::Enabled(msg(SetupMsg::PickModel(index))),
                        );
                        if let Some(window) = entry.context_window_tokens {
                            row =
                                row.meta(format!("{} tokens", crate::units::tokens(window.into())));
                        }
                        row.view(ctx)
                    }))
                    .spacing(ctx.space(Spacing::Xxs)),
                );
            }
        }
    }
    card(ctx, body)
}
