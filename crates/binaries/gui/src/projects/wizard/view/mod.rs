//! The session settings form.
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::projects::CatalogMsg;
use crate::ui::{ActionState, Ctx, Field, FieldState, ModalSize};
use crate::wizard::{Nav, anchored, outline};

use super::{Wizard, WizardMsg};

mod model;
mod policy;

pub(super) fn m(message: WizardMsg) -> Message {
    Message::Catalog(CatalogMsg::Wizard(message))
}

fn nav(nav: Nav) -> Message {
    m(WizardMsg::Nav(nav))
}

/// A labelled-field text input in the wizard's style.
pub(super) fn input<'a>(
    l: Ctx,
    field: Option<super::check::Field>,
    hint: &'a str,
    value: &'a str,
    on: fn(String) -> WizardMsg,
) -> Element<'a, Message> {
    let input = Field::new(
        l,
        hint,
        hint,
        value,
        FieldState::Editable(Box::new(move |s| m(on(s)))),
    )
    .quiet();
    match field {
        Some(field) => input.id(field.input_id()).into(),
        None => input.into(),
    }
}

/// The mounted one-page form or session creation wizard.
pub(crate) fn view<'a>(
    app: &'a App,
    l: Ctx,
    owner: crate::app::LayerId,
    w: &'a Wizard,
) -> Element<'a, Message> {
    let progress = w.submission.as_ref().map(|submission| {
        crate::form::progress(
            l,
            submission,
            |job| job.label().into(),
            |issue| match issue {
                crate::form::PhaseFailure::UnexpectedReply => {
                    client_present::Wording::label("The master sent an unexpected reply")
                        .with_detail(
                            "Retry resends the same request to recover its original result.",
                        )
                }
                _ => issue.wording(),
            },
        )
    });
    let blocked = app.wizard_blocked(w);
    let scope = move |action| Message::FormAction {
        owner,
        action: Box::new(action),
    };
    let state = match (w.busy(), blocked.as_ref()) {
        (true, _) => ActionState::Pending,
        (false, Some(reason)) => ActionState::Disabled(
            client_present::Wording::label("Save is unavailable").with_detail(reason.clone()),
        ),
        (false, None) => ActionState::Enabled(nav(Nav::Primary)),
    };
    let fields: Element<'a, Message> = if w.edits_locked() {
        crate::ui::para(
            l,
            "Finish the current request before editing.",
            Type::Small,
            l.pal.muted,
        )
        .into()
    } else if w.existing.is_none() {
        if w.rules_failed {
            column![
                crate::ui::para(
                    l,
                    "Could not read the current settings.",
                    Type::Body,
                    l.pal.red
                ),
                outline(l, "Try again", m(WizardMsg::ReloadRules)),
            ]
            .spacing(l.space(Spacing::Md))
            .into()
        } else {
            crate::ui::para(l, "Reading the current settings…", Type::Body, l.pal.muted).into()
        }
    } else {
        column![
            model::model(app, l, w),
            model::mode(app, l, w),
            policy::permissions(app, l, w),
            policy::wait(l, w)
        ]
        .spacing(l.space(Spacing::Lg))
        .into()
    };
    let body: Element<'a, Message> = anchored(
        column![fields]
            .extend(progress)
            .spacing(l.space(Spacing::Lg)),
    )
    .into();
    crate::form::modal(
        l,
        owner,
        "Session settings",
        ModalSize::Large,
        body.map(scope),
        state,
    )
}
