//! Creation wizard chrome with step navigation and progress.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::Element;
use iced::widget::column;

use crate::app::Message;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Modal, ModalSize};

use super::{Flow, Nav, anchored, stepper};

/// Everything the frame needs from a wizard.
pub(crate) struct Chrome<'a> {
    /// The wizard's name, e.g. "Set up hn-code".
    pub(crate) title: &'a str,
    pub(crate) flow: &'a Flow,
    pub(crate) body: StepContent<'a>,
    /// Label of the primary button on this step.
    pub(crate) primary: &'a str,
    /// Why the primary button is disabled, shown beside it.
    pub(crate) blocked: Option<String>,
    /// Label of the Cancel button; `None` hides it.
    pub(crate) cancel: Option<&'a str>,
    /// Whether a Back button is offered.
    pub(crate) back: bool,
    pub(crate) wrap: fn(Nav) -> Message,
}

/// The primary action of a wizard or connection flow.
pub(crate) fn solid<'a>(ctx: Ctx, label: &str, on: Option<Message>) -> Element<'a, Message> {
    let state = on.map_or_else(
        || {
            ActionState::Disabled(client_present::Wording::label(
                "Complete the required fields first",
            ))
        },
        ActionState::Enabled,
    );
    Action::new(label, ActionKind::Primary, state).view(ctx)
}

/// A secondary action within the flow.
pub(crate) fn outline<'a>(ctx: Ctx, label: &str, on: Message) -> Element<'a, Message> {
    Action::new(label, ActionKind::Secondary, ActionState::Enabled(on)).view(ctx)
}

/// The active step or its owner's typed submission progress.
pub(crate) enum StepContent<'a> {
    Fields(Element<'a, Message>),
    Submitting(Element<'a, Message>),
    Retry(Element<'a, Message>),
}

/// The wizard's step or submission progress, with its actions kept visible.
pub(crate) fn frame<'a>(ctx: Ctx, c: Chrome<'a>) -> Element<'a, Message> {
    let flow = c.flow;
    let wrap = c.wrap;
    let (body, label, action, fields, busy) = match c.body {
        StepContent::Fields(body) => {
            let action = c.blocked.as_ref().map_or_else(
                || ActionState::Enabled(wrap(Nav::Primary)),
                |reason| {
                    ActionState::Disabled(
                        client_present::Wording::label("Complete the required fields")
                            .with_detail(reason.clone()),
                    )
                },
            );
            (body, c.primary, action, true, false)
        }
        StepContent::Submitting(body) => (body, "Working", ActionState::Pending, false, true),
        StepContent::Retry(body) => (
            body,
            "Retry",
            ActionState::Enabled(wrap(Nav::Primary)),
            false,
            false,
        ),
    };
    let mut actions = vec![Action::new(label, ActionKind::Primary, action)];
    if fields && c.back && flow.current() > 0 {
        actions.push(Action::new(
            "Back",
            ActionKind::Secondary,
            ActionState::Enabled(wrap(Nav::Back)),
        ));
    }
    if let Some(label) = c.cancel.filter(|_| !busy) {
        actions.push(Action::new(
            label,
            ActionKind::Ghost,
            ActionState::Enabled(wrap(Nav::Cancel)),
        ));
    }
    let step = stepper(ctx, flow.titles(), flow.current());
    let body = anchored(column![step, body].spacing(ctx.space(Spacing::Md)));
    Modal::new(ctx, c.title, ModalSize::Large, body, actions, None).into()
}
