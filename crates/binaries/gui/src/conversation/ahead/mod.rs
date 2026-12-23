//! What waits for approval or runs beyond the part of the conversation verified so far.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AheadApproval, AheadView, ScriptRowView, SessionView};
use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::approvals::{ApprovalMsg, MAX_SHOWN};
use crate::icons::{Icon, icon};
use crate::theme::{self, IconSize, Radius, Type};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Line, SEMIBOLD, Spacing, keyed_column};

use super::tool;

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

/// One waiting call from its preview; it offers refusing only.
fn waiting<'a>(app: &App, l: Ctx, view: &SessionView, ask: &AheadApproval) -> Element<'a, Message> {
    let p = l.pal;
    let kind = client_present::tool_kind(&ask.tool);
    let subject = first_line(&client_present::args_subject(&ask.tool, &ask.args_preview));
    let text = format!("{} {subject}", client_present::tool_request(kind));
    let key = (view.session, ask.id);
    let deny = app.unanswered(key).then(|| {
        Action::new(
            client_present::approval_answer(client_present::ApprovalAnswer::Deny),
            ActionKind::Secondary,
            ActionState::Enabled(Message::Approval(ApprovalMsg::Deny(key))),
        )
        .id(format!("ahead-deny:{}:{}", view.session.id(), ask.id))
        .view(l)
    });
    row![
        icon(tool::icon_of(kind), l.icon_size(IconSize::Sm), p.muted),
        Line::new(l, text.trim_end().to_owned())
            .size(Type::Small)
            .color(p.text)
            .width(Fill),
        deny,
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center)
    .into()
}

/// One open call that waits for nobody here.
fn running<'a>(l: Ctx, call: &ScriptRowView) -> Element<'a, Message> {
    let p = l.pal;
    let kind = client_present::tool_kind(&call.tool);
    let verb = if call.started {
        client_present::tool_verb(kind, false)
    } else {
        client_present::tool_request(kind)
    };
    let subject = first_line(&client_present::row_subject(call));
    row![
        icon(tool::icon_of(kind), l.icon_size(IconSize::Sm), p.muted),
        Line::new(l, format!("{verb} {subject}").trim_end().to_owned())
            .size(Type::Small)
            .color(p.muted)
            .width(Fill),
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center)
    .into()
}

fn script(ahead: &AheadView) -> Option<String> {
    // A long script's preview holds no readable title.
    let source = client_present::source_in(&ahead.script.as_ref()?.args_preview);
    let title = source.map(|source| client_present::script_title(&source));
    let verb = client_present::tool_verb(client_present::ToolKind::Script, false);
    let text = format!("{verb} {}", title.unwrap_or_default());
    Some(text.trim_end().to_owned())
}

/// The card under the transcript while replay has yet to reach what waits or runs.
pub(super) fn view<'a>(app: &App, l: Ctx, view: &SessionView) -> Option<Element<'a, Message>> {
    let ahead = view.ahead.as_deref()?;
    let p = l.pal;
    let waits = !ahead.approvals.is_empty();
    let head = waits.then(|| {
        row![
            icon(Icon::Alert, l.icon_size(IconSize::Sm), p.amber),
            l.label(client_present::waiting_ahead(ahead), Type::Body, p.text)
                .font(SEMIBOLD),
        ]
        .spacing(l.space(Spacing::Sm))
        .align_y(Center)
    });
    let asks = ahead.approvals.iter().take(MAX_SHOWN);
    let rows = keyed_column(
        asks.map(|ask| (ask.id, waiting(app, l, view, ask)))
            .collect::<Vec<_>>(),
    )
    .spacing(l.space(Spacing::Xs));
    let rest = ahead.approvals.len().saturating_sub(MAX_SHOWN);
    let more = (rest > 0).then(|| l.label(format!("+{rest} more"), Type::Small, p.muted));
    let script = script(ahead).map(|text| Line::new(l, text).size(Type::Small).color(p.muted));
    let calls = client_present::running_ahead(ahead).map(|count| {
        let shown = ahead.running().take(MAX_SHOWN);
        let shown = shown.map(|call| (call.call_id, running(l, call)));
        column![
            l.label(count, Type::Small, p.muted),
            keyed_column(shown.collect::<Vec<_>>()).spacing(l.space(Spacing::Xs)),
        ]
        .spacing(l.space(Spacing::Xs))
    });
    let limits = waits.then(|| l.label(client_present::ahead_limits(), Type::Small, p.muted));
    let body = column![head, script, rows, more, calls, limits].spacing(l.space(Spacing::Sm));
    Some(
        container(body)
            .width(Fill)
            .padding(l.space(Spacing::Lg))
            .style(theme::bordered(p, p.raised, l.radius(Radius::Md)))
            .into(),
    )
}
