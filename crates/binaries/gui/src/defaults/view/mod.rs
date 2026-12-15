//! The defaults screen, worded only by `client-present`.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{Action as Perm, Case, Wording};
use client_state::re_exports::ProfileId;
use client_state::view::{IntentFailure, Mode, Permission, SessionDefaults};
use iced::Element;
use iced::widget::column;

use crate::app::{Message, Severity};
use crate::theme::Type;
use crate::ui::{
    Action, ActionKind, ActionState, ChoiceRow, Ctx, Mark, Modal, ModalSize, Problem, Spacing,
    para, section,
};

use super::DefaultsMsg;

fn msg(message: DefaultsMsg) -> Message {
    Message::Defaults(message)
}

/// What the screen shows.
pub(crate) struct Props {
    pub(crate) defaults: Option<SessionDefaults>,
    pub(crate) models: Vec<(ProfileId, String)>,
    pub(crate) saving: bool,
    pub(crate) failure: Option<IntentFailure>,
}

fn row(ctx: Ctx, wording: Wording, mark: Mark, state: ActionState) -> Element<'static, Message> {
    let mut row = ChoiceRow::new(wording.headline.into_owned(), mark, state);
    if let Some(detail) = wording.detail {
        row = row.detail(detail.into_owned());
    }
    row.view(ctx)
}

fn heading(wording: Wording) -> String {
    wording.headline(Case::Sentence)
}

fn rows(ctx: Ctx, props: &Props, defaults: SessionDefaults) -> Element<'static, Message> {
    let press = |message| {
        if props.saving {
            ActionState::Pending
        } else {
            ActionState::Enabled(msg(message))
        }
    };
    let modes = column(
        [Mode::Agent, Mode::Plan, Mode::Ask]
            .into_iter()
            .map(|mode| {
                row(
                    ctx,
                    client_present::mode_effect(mode, Some(defaults.permissions())),
                    Mark::Tick(defaults.mode == mode),
                    press(DefaultsMsg::Mode(mode)),
                )
            }),
    )
    .spacing(ctx.space(Spacing::Xxs));
    let toggle = |on: bool| {
        if on {
            Permission::Ask
        } else {
            Permission::Allow
        }
    };
    let allowed = column![
        row(
            ctx,
            client_present::reads_always_allowed(),
            Mark::Locked,
            ActionState::Enabled(Message::Noop),
        ),
        row(
            ctx,
            client_present::permission(Perm::Edit, Permission::Allow),
            Mark::Box(defaults.edit == Permission::Allow),
            press(DefaultsMsg::Edit(toggle(
                defaults.edit == Permission::Allow
            ))),
        ),
        row(
            ctx,
            client_present::permission(Perm::RunCommands, Permission::Allow),
            Mark::Box(defaults.run_commands == Permission::Allow),
            press(DefaultsMsg::Commands(toggle(
                defaults.run_commands == Permission::Allow
            ))),
        ),
    ]
    .spacing(ctx.space(Spacing::Xxs));
    let mut body = column![
        section(
            ctx,
            &heading(client_present::defaults_mode_heading()),
            modes
        ),
        section(
            ctx,
            &heading(client_present::defaults_permissions_heading()),
            allowed,
        ),
    ]
    .spacing(ctx.space(Spacing::Lg));
    if !props.models.is_empty() {
        let models = column(props.models.iter().map(|(id, name)| {
            ChoiceRow::new(
                name.clone(),
                Mark::Tick(defaults.default_profile == Some(*id)),
                press(DefaultsMsg::Model(*id)),
            )
            .view(ctx)
        }))
        .spacing(ctx.space(Spacing::Xxs));
        body = body.push(section(
            ctx,
            &heading(client_present::defaults_model_heading()),
            models,
        ));
    }
    body.into()
}

pub(crate) fn body(ctx: Ctx, props: &Props) -> Element<'static, Message> {
    let scope = client_present::defaults_scope();
    let mut body = column![para(
        ctx,
        scope
            .detail
            .map(std::borrow::Cow::into_owned)
            .unwrap_or_default(),
        Type::Small,
        ctx.pal.muted,
    )]
    .spacing(ctx.space(Spacing::Lg));
    match props.defaults {
        Some(defaults) => body = body.push(rows(ctx, props, defaults)),
        None => {
            body = body.push(para(
                ctx,
                client_present::reading_defaults().headline(Case::Sentence),
                Type::Body,
                ctx.pal.muted,
            ));
        }
    }
    if let Some(failure) = &props.failure {
        let cause = client_present::failure(failure, None);
        body = body.push(
            Problem::new(Severity::Error, "The defaults could not be saved")
                .body(cause.headline.into_owned())
                .actions([Action::new(
                    "Try again",
                    ActionKind::Secondary,
                    ActionState::Enabled(msg(DefaultsMsg::Retry)),
                )])
                .view(ctx),
        );
    }
    body.into()
}

pub(crate) fn view(ctx: Ctx, props: &Props) -> Element<'static, Message> {
    Modal::new(
        ctx,
        heading(client_present::defaults_title()),
        ModalSize::Medium,
        body(ctx, props),
        [Action::new(
            "Done",
            ActionKind::Primary,
            ActionState::Enabled(Message::DismissLayer),
        )],
        Some(Message::DismissLayer),
    )
    .into()
}
