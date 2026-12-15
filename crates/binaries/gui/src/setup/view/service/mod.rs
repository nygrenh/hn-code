//! The service choice of Setup: a provider, its key and its model.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Case;
use client_state::view::ProviderKind;
use iced::widget::{column, row};
use iced::{Center, Element, Fill};

use crate::app::{Message, Severity};
use crate::theme::Type;
use crate::ui::{
    Action, ActionKind, ActionState, ChoiceRow, Ctx, Field, FieldState, Mark, Problem, Spacing,
    para,
};

use super::super::{Detect, Setup, SetupMsg, Source};
use super::{Props, card, msg};

const KEY_ID: &str = "setup-key";

/// The masked key field with its Show button.
pub(super) fn key_row<'a>(
    ctx: Ctx,
    setup: &Setup,
    label: &str,
    submit: Option<Message>,
) -> Element<'a, Message> {
    let shown = setup.show_key;
    let mut field = Field::new(
        ctx,
        label.to_owned(),
        "Paste the key",
        setup.key.expose().to_owned(),
        FieldState::Editable(Box::new(|text| {
            msg(SetupMsg::Key(crate::connection::SecretText::new(text)))
        })),
    )
    .id(KEY_ID)
    .secure(!shown)
    .quiet();
    if let Some(submit) = submit {
        field = field.on_submit(submit);
    }
    row![
        Element::from(field),
        Action::new(
            if shown { "Hide" } else { "Show" },
            ActionKind::Ghost,
            ActionState::Enabled(msg(SetupMsg::ShowKey(!shown))),
        )
        .view(ctx),
    ]
    .spacing(ctx.space(Spacing::Sm))
    .align_y(Center)
    .into()
}

pub(super) fn view<'a>(ctx: Ctx, props: &Props<'a>, searched: bool) -> Element<'a, Message> {
    let setup = props.setup;
    let kind = match setup.source {
        Source::Service(kind) => kind,
        Source::Found => ProviderKind::OpenRouter,
    };
    let mut body = column![].spacing(ctx.space(Spacing::Md));
    if searched && matches!(setup.detect, Detect::NotFound) {
        let none = client_present::local_server(&client_state::view::LocalServerFinding::NoneFound);
        body = body.push(
            Problem::new(Severity::Warning, none.headline.into_owned())
                .body(
                    none.detail
                        .map(std::borrow::Cow::into_owned)
                        .unwrap_or_default(),
                )
                .actions([Action::new(
                    client_present::look_again().headline(Case::Sentence),
                    ActionKind::Secondary,
                    ActionState::Enabled(msg(SetupMsg::LookAgain)),
                )])
                .view(ctx),
        );
    } else if matches!(setup.detect, Detect::Found { .. }) {
        body = body.push(
            Action::new(
                client_present::use_found_server().headline(Case::Sentence),
                ActionKind::Ghost,
                ActionState::Enabled(msg(SetupMsg::UseFound)),
            )
            .view(ctx),
        );
    }
    for choice in [ProviderKind::OpenRouter, ProviderKind::OpenAi] {
        let wording = client_present::service(choice);
        let mut row = ChoiceRow::new(
            wording.headline.into_owned(),
            Mark::Tick(kind == choice),
            ActionState::Enabled(msg(SetupMsg::UseService(choice))),
        );
        if let Some(detail) = wording.detail {
            row = row.detail(detail.into_owned());
        }
        body = body.push(row.view(ctx));
    }
    let help = client_present::key_help(kind);
    let mut key = column![key_row(
        ctx,
        setup,
        &help.headline.clone().into_owned(),
        None
    )]
    .spacing(ctx.space(Spacing::Xxs));
    if let Some(detail) = help.detail {
        key = key.push(para(ctx, detail.into_owned(), Type::Caption, ctx.pal.muted));
    }
    body = body.push(key);
    let model = client_present::model_id_label();
    let mut field = Field::new(
        ctx,
        model.headline.clone().into_owned(),
        "",
        setup.model.clone(),
        FieldState::Editable(Box::new(|text| msg(SetupMsg::ModelId(text)))),
    );
    if let Some(detail) = model.detail {
        field = field.hint(detail.into_owned());
    }
    body = body.push(field);
    if kind == ProviderKind::OpenAi {
        body = body.push(address(ctx, setup));
    }
    card(ctx, body)
}

fn address<'a>(ctx: Ctx, setup: &Setup) -> Element<'a, Message> {
    let label = client_present::address_label();
    if !setup.address_open && setup.address.trim().is_empty() {
        return Action::new(
            "Use another address",
            ActionKind::Ghost,
            ActionState::Enabled(msg(SetupMsg::AddressOpen(true))),
        )
        .view(ctx);
    }
    let mut field = Field::new(
        ctx,
        label.headline.clone().into_owned(),
        "",
        setup.address.clone(),
        FieldState::Editable(Box::new(|text| msg(SetupMsg::Address(text)))),
    );
    if let Some(detail) = label.detail {
        field = field.hint(detail.into_owned());
    }
    field.into()
}
