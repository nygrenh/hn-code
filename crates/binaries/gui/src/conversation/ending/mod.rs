//! How a finished turn ended: model, time, token usage and billed cost, and
//! the served model when routing picked another one.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{IconSize, Radius};

use crate::theme::{Control, Type};

use crate::ui::Spacing;

use client_state::view::{Q, TurnOutcome, TurnState, TurnView, UsageView, WorkStatus, format_usd};
use iced::widget::{column, container, row};
use iced::{Center, Element};

use crate::app::Message;
use crate::errors::ending_lines;
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Ctx, Line, MEDIUM, Tip, TipPosition};
use crate::units::tokens;

/// `in 12.3k, out 1.1k, reason 800, cache 4k, $0.0042`; `None` without usage.
///
/// A missing cost is left out rather than shown as `$0.00`.
pub(crate) fn usage_line(usage: &UsageView) -> Option<String> {
    let mut parts = Vec::new();
    let mut count = |label: &str, n: u64| {
        if n > 0 {
            parts.push(format!("{label} {}", tokens(n)));
        }
    };
    count("in", usage.input);
    count("out", usage.output);
    count("reason", usage.reasoning);
    count("cache", usage.cache_read);
    if let Some(cost) = usage.cost {
        parts.push(format_usd(cost));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// The model that served the turn, when it differs from the requested one.
pub(crate) fn served_instead(turn: &TurnView) -> Option<&str> {
    turn.served_model().filter(|served| *served != turn.model)
}

/// What a finished turn cost: a quiet line, and the served model when routing picked another.
pub(super) struct Meta<'a> {
    pub(super) line: Element<'a, Message>,
    pub(super) served: Option<Element<'a, Message>>,
}

/// Model and time, with the usage and the session's `total` cost in a tip; `None` while the
/// turn runs.
pub(super) fn meta<'a>(l: Ctx, turn: &'a TurnView, total: Option<&str>) -> Option<Meta<'a>> {
    let p = l.pal;
    let TurnState::Finished(f) = &turn.state else {
        return None;
    };
    let line: Element<'a, Message> = Line::new(l, model_and_duration(turn, f.active_ms))
        .size(Type::Caption)
        .color(p.muted)
        .into();
    let usage = usage_line(&turn.usage).into_iter();
    let usage: Vec<_> = usage.chain(total.map(str::to_owned)).collect();
    let usage = (!usage.is_empty()).then(|| usage.join("\n"));
    let line = match usage {
        Some(usage) => Tip::new(usage).position(TipPosition::Top).wrap(l, line),
        None => line,
    };
    let served = served_instead(turn).map(|served| {
        container(
            Line::new(l, format!("served by {served}"))
                .size(Type::Caption)
                .color(p.muted),
        )
        .padding([l.space(Spacing::Xxs), l.space(Spacing::Sm)])
        .style(theme::pill(p.raised, l.radius(Radius::Full)))
        .into()
    });
    Some(Meta { line, served })
}

fn model_and_duration(turn: &TurnView, active_ms: u64) -> String {
    format!("{}, {}", turn.model, client_present::duration(active_ms))
}

pub(super) fn working(l: Ctx, status: WorkStatus) -> Element<'static, Message> {
    let waiting = status.waiting_on.is_some();
    let wording = client_present::working(status.phase, status.ahead, waiting);
    working_line(l, &wording.headline, waiting)
}

/// The sparkle and one line under a busy turn; amber while the agent waits for the user.
pub(crate) fn working_line(l: Ctx, headline: &str, waiting: bool) -> Element<'static, Message> {
    let p = l.pal;
    let color = if waiting { p.amber } else { p.accent };
    row![
        icon(Icon::Sparkles, l.icon_size(IconSize::Sm), color),
        Line::new(l, headline.to_owned())
            .size(Type::Small)
            .color(p.muted),
    ]
    .spacing(l.space(Spacing::Md))
    .align_y(Center)
    .into()
}

pub(super) fn ending<'a>(
    l: Ctx,
    master: client_state::re_exports::MasterId,
    turn: &'a TurnView,
) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let TurnState::Finished(f) = &turn.state else {
        return None;
    };
    if f.outcome == TurnOutcome::Completed && f.effects.is_none() && !f.cleanup_incomplete {
        return None;
    }
    let (text, details) = ending_lines(f);
    let head = row![
        icon(Icon::Square, l.icon_size(IconSize::Xs), p.muted),
        l.label(text, Type::Small, p.muted).font(MEDIUM)
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center);
    let details = details
        .into_iter()
        .map(|line| l.label(line, Type::Caption, p.faint).into());
    let replacement = client_present::turn_ending(f, turn.profile)
        .failure
        .and_then(|failure| match failure.next {
            Some(client_present::NextStep::ReplaceKey {
                profile: Some(profile),
            }) => Some(profile),
            _ => None,
        })
        .map(|profile| {
            crate::ui::Action::new(
                "Replace key",
                crate::ui::ActionKind::Secondary,
                crate::ui::ActionState::Enabled(Message::ReplaceProfileKey(Q::new(
                    master, profile,
                ))),
            )
            .id(format!("replace-profile-key:{master}:{profile}"))
            .view(l)
        });
    Some(
        column![head]
            .extend(details)
            .push(replacement)
            .spacing(l.space(Spacing::Sm))
            .into(),
    )
}
