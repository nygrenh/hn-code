//! Project and session forms, creation wizard and partial cleanup confirmation.
use crate::prelude::*;

use crate::theme::{Radius, Type};

use crate::ui::Spacing;

use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::projects::CatalogMsg;
use crate::theme;
use crate::ui::{ActionState, Ctx, Field, FieldState, ModalSize};
use crate::wizard::{Chrome, Nav, StepContent, anchored, frame, outline};

use super::{Kind, Leave, Page, Wizard, WizardMsg};

mod model;
mod policy;
mod project;
mod review;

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
            |job| job.label(w.kind).into(),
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
    if w.kind != Kind::Session {
        let state = match (w.busy(), blocked.as_ref()) {
            (true, _) => ActionState::Pending,
            (false, Some(reason)) => ActionState::Disabled(
                client_present::Wording::label("Save is unavailable").with_detail(reason.clone()),
            ),
            (false, None) => ActionState::Enabled(nav(Nav::Primary)),
        };
        let fields: Element<'a, Message> = if w.edits_locked() && w.checking.is_none() {
            crate::ui::para(
                l,
                "Finish the current request before editing.",
                Type::Small,
                l.pal.muted,
            )
            .into()
        } else if w.kind == Kind::Project {
            project::form(app, l, w)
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
        return crate::form::modal(
            l,
            owner,
            w.kind.title(),
            ModalSize::Large,
            body.map(scope),
            state,
        );
    }
    let body = if let Some(progress) = progress {
        if w.busy() {
            StepContent::Submitting(progress)
        } else if w.edits_locked() && blocked.is_none() {
            StepContent::Retry(progress)
        } else if w.edits_locked() {
            StepContent::Fields(progress)
        } else {
            StepContent::Fields(
                column![step(app, l, w), progress]
                    .spacing(l.space(Spacing::Lg))
                    .into(),
            )
        }
    } else {
        StepContent::Fields(step(app, l, w))
    };
    let chrome = Chrome {
        title: w.kind.title(),
        flow: &w.flow,
        body,
        primary: if w.page() == Page::Review {
            "Start session"
        } else {
            "Next"
        },
        blocked,
        cancel: Some("Cancel"),
        back: !w.edits_locked(),
        wrap: nav,
    };
    crate::wizard::frame(l, chrome).map(scope)
}

fn step<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    match w.page() {
        Page::Project => project::pick(app, l, w),
        Page::Model => model::model(app, l, w),
        Page::Mode => model::mode(app, l, w),
        Page::Permissions => policy::permissions(app, l, w),
        Page::Wait => policy::wait(l, w),
        Page::Title => policy::title(l, w),
        Page::Review => review::review(app, l, w),
    }
}

/// The question shown when closing would leave something behind or unfinished.
pub(crate) fn leave_question(
    app: &App,
    owner: crate::app::LayerId,
    l: Ctx,
) -> Element<'_, Message> {
    let Some(w) = app.layers.wizard() else {
        return iced::widget::Space::new().into();
    };
    let p = l.pal;
    let named = |id| {
        app.model
            .list
            .projects
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| w.name_shown(), |p| p.name.clone())
    };
    let mut lines = Vec::new();
    if w.cleanup_failed {
        lines.push("Could not confirm removal. The remaining items are listed below.".to_owned());
    }
    if w.busy() {
        lines.push(
            "hn-code is still waiting for the master. If you close now, what was already sent may still appear in your lists."
                .to_owned(),
        );
    } else {
        if let Some(project) = w.confirmed_project {
            lines.push(format!("The project {} was added.", named(project)));
        }
        if let Some(session) = w.created {
            let name = crate::app::layers::named_session(app, session);
            lines.push(format!(
                "Deleting {name} will remove its history. Project files stay."
            ));
        }
        if let Some(project) = w.confirmed_project {
            lines.push(format!(
                "Removal will archive the project “{}”.",
                named(project)
            ));
        }
    }
    let action = |choice| crate::app::layers::owned_action(owner, m(WizardMsg::Leave(choice)));
    let mut buttons = row![Space::new().width(Fill)].spacing(l.space(Spacing::Md));
    buttons = buttons.push(outline(
        l,
        if w.busy() { "Keep waiting" } else { "Go back" },
        action(Leave::Stay),
    ));
    buttons = buttons.push(outline(
        l,
        if w.busy() { "Close anyway" } else { "Keep it" },
        action(Leave::Keep),
    ));
    if !w.busy() {
        buttons = buttons.push(outline(l, "Remove it", action(Leave::Remove)));
    }
    let mut col = column![].spacing(l.space(Spacing::Sm));
    for line in lines {
        col = col.push(l.label(line, Type::Body, p.text));
    }
    container(col.push(buttons).align_x(Center))
        .padding(l.space(Spacing::Md))
        .width(Fill)
        .style(theme::bordered(
            p,
            theme::alpha(p.amber, 0.14),
            l.radius(Radius::Md),
        ))
        .into()
}
