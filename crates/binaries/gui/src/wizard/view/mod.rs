//! The wizard frame: header, body, discard question, phases and footer.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Line, Modal, ModalSize, SEMIBOLD, Scroll,
};

use super::{Flow, Nav, PhaseState, anchored, stepper};

/// Everything the frame needs from a wizard.
pub(crate) struct Chrome<'a> {
    /// The wizard's name, e.g. "Set up hn-code".
    pub(crate) title: &'a str,
    pub(crate) flow: &'a Flow,
    pub(crate) body: Element<'a, Message>,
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

fn phases<'a>(l: Ctx, flow: &'a Flow) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(Spacing::Md.pixels());
    for phase in flow.submission.phases() {
        let (mark, color, note) = match &phase.state {
            PhaseState::Pending => ("○", p.faint, None),
            PhaseState::Running => ("…", p.amber, Some("working".to_owned())),
            PhaseState::Done => ("✓", p.green, Some("done".to_owned())),
            PhaseState::Failed(why) => ("✗", p.red, Some(why.text())),
        };
        let mut line = column![
            row![
                l.label(mark, 14.0, color).width(18),
                l.label(phase.label.as_str(), 13.5, p.text),
            ]
            .spacing(Spacing::Sm.pixels())
        ]
        .spacing(Spacing::Xs.pixels());
        if let Some(note) = note {
            line = line.push(row![Space::new().width(24), l.label(note, 12.0, color)]);
        }
        col = col.push(line);
    }
    col.into()
}

/// A wizard appears as a layer or takes over the initial setup window.
pub(crate) enum Surface {
    Overlay,
    Window,
}

/// The wizard's step or submission progress, with its actions kept visible.
pub(crate) fn frame<'a>(ctx: Ctx, c: Chrome<'a>, surface: Surface) -> Element<'a, Message> {
    let flow = c.flow;
    let wrap = c.wrap;
    let submitting = !flow.submission.phases().is_empty();
    let failed = flow.submission.failed().is_some();
    let busy = flow.submission.is_busy();
    let (label, state) = if failed {
        ("Retry", ActionState::Enabled(wrap(Nav::Primary)))
    } else if busy {
        ("Working", ActionState::Pending)
    } else if let Some(reason) = c.blocked.clone() {
        (
            c.primary,
            ActionState::Disabled(
                client_present::Wording::label("Complete the required fields").with_detail(reason),
            ),
        )
    } else {
        (c.primary, ActionState::Enabled(wrap(Nav::Primary)))
    };
    let mut actions = vec![Action::new(label, ActionKind::Primary, state)];
    if (c.back && flow.current() > 0 || failed) && !busy {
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
    let body = if submitting {
        phases(ctx, flow)
    } else {
        c.body
    };
    let status = (!submitting).then_some(c.blocked).flatten();
    let step = stepper(ctx, flow.titles(), flow.current());
    let body = anchored(column![step, body].spacing(Spacing::Md.pixels()));
    match surface {
        Surface::Overlay => Modal::new(ctx, c.title, ModalSize::Large, body, actions, None).into(),
        Surface::Window => column![
            ctx.label(c.title, 18.0, ctx.pal.text).font(SEMIBOLD),
            Scroll::new(ctx, body).height(Fill),
            ActionBar::new(ctx, Line::new(ctx, status.unwrap_or_default()), actions),
        ]
        .spacing(Spacing::Lg.pixels())
        .height(Fill)
        .into(),
    }
}

/// The last screen: what happened and the next action.
pub(crate) fn done_screen<'a>(
    l: Ctx,
    headline: String,
    detail: String,
    action: &'a str,
    on_action: Message,
) -> Element<'a, Message> {
    let p = l.pal;
    container(
        column![
            icon(Icon::Check, 30.0, p.green),
            l.label(headline, 20.0, p.text).font(SEMIBOLD),
            l.label(detail, 13.0, p.muted),
            solid(l, action, Some(on_action)),
        ]
        .spacing(Spacing::Md.pixels())
        .align_x(Center),
    )
    .center(Fill)
    .into()
}
