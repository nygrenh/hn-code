//! The inline approval card and the resolved line under a tool call.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::re_exports::SessionId;
use client_state::view::{ApprovalView, Q, RuleMatcher, ToolCallView};
use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::model::Model;
use crate::theme;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Field, FieldState, Line, SEMIBOLD, Tip,
};

use super::{ApprovalMsg, Draft, MatcherKind, RuleDraft};

/// What a card needs besides the approval.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CardCx<'a> {
    pub(crate) look: Ctx,
    pub(crate) session: Q<SessionId>,
    pub(crate) layers: &'a crate::app::LayerStack,
    pub(crate) model: &'a Model,
    /// Whether intents reach a runtime.
    pub(crate) connected: bool,
}

fn msg(m: ApprovalMsg) -> Message {
    Message::Approval(m)
}

fn remember_editor<'a>(cx: CardCx<'a>, key: super::Key, d: &'a RuleDraft) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let kinds = crate::ui::choice(
        l,
        MatcherKind::ALL.map(|kind| {
            crate::ui::Choice::new(
                kind.label(),
                ActionState::Enabled(msg(ApprovalMsg::Matcher(key, kind))),
            )
        }),
        MatcherKind::ALL.iter().position(|kind| *kind == d.kind),
    );
    let mut col = column![
        l.label(
            format!(
                "Always allow {} to {} in this session",
                d.tool(),
                client_present::tool_effect(d.effect()).headline(client_present::Case::Lower)
            ),
            12.0,
            p.muted
        ),
        container(kinds)
            .padding(Spacing::Xs.pixels())
            .style(theme::bordered(p, p.raised, theme::R_MD)),
    ]
    .spacing(Spacing::Sm.pixels());
    if let Some(value) = d.text() {
        let hint = match d.kind {
            MatcherKind::PathGlob => "src/**/*.rs",
            _ => "cargo test",
        };
        col = col.push(Field::new(
            l,
            "Matching value",
            hint,
            value,
            FieldState::Editable(Box::new(move |t| msg(ApprovalMsg::MatcherText(key, t)))),
        ));
    }
    let go = d.rule().map_or_else(
        || {
            ActionState::Disabled(client_present::Wording::label(
                "Enter a matching rule first",
            ))
        },
        |_| ActionState::Enabled(msg(ApprovalMsg::ApproveRemembered(key))),
    );
    col.push(ActionBar::new(
        l,
        Line::new(l, ""),
        [
            Action::new("Approve & remember", ActionKind::Primary, go),
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(msg(ApprovalMsg::Cancel(key))),
            ),
        ],
    ))
    .into()
}

fn deny_editor<'a>(cx: CardCx<'a>, key: super::Key, reason: &'a str) -> Element<'a, Message> {
    let l = cx.look;
    column![
        Field::new(
            l,
            "Reason for the model (optional)",
            "",
            reason,
            FieldState::Editable(Box::new(move |t| msg(ApprovalMsg::DenyReason(key, t))))
        )
        .on_submit(msg(ApprovalMsg::Deny(key))),
        ActionBar::new(
            l,
            Line::new(l, ""),
            [
                Action::new(
                    "Deny",
                    ActionKind::Danger,
                    ActionState::Enabled(msg(ApprovalMsg::Deny(key)))
                ),
                Action::new(
                    "Cancel",
                    ActionKind::Secondary,
                    ActionState::Enabled(msg(ApprovalMsg::Cancel(key)))
                ),
            ]
        ),
    ]
    .spacing(Spacing::Sm.pixels())
    .into()
}

/// The card of a pending approval: Approve, Approve & remember, Deny with a reason.
pub(crate) fn card<'a>(
    cx: CardCx<'a>,
    call: &'a ToolCallView,
    a: &'a ApprovalView,
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let key = (cx.session, a.id);
    let effects = a
        .effects
        .iter()
        .map(|effect| client_present::tool_effect(*effect).headline(client_present::Case::Lower))
        .collect::<Vec<_>>()
        .join(", ");
    let mut col = column![
        row![
            icon(Icon::Alert, 14.0, p.amber),
            l.label(format!("{} needs approval", a.tool), 13.0, p.text)
                .font(SEMIBOLD),
        ]
        .spacing(Spacing::Md.pixels())
        .align_y(Center)
    ]
    .spacing(Spacing::Md.pixels());
    if !effects.is_empty() {
        col = col.push(l.label(format!("Effects: {effects}"), 12.0, p.muted));
    }
    if !a.args_preview.is_empty() {
        col = col.push(crate::conversation::tool::output_block(
            l,
            a.args_preview.clone(),
            p.text,
        ));
    }
    let target = super::target(key);
    if let Some(failure) = cx
        .model
        .outcome_for(target)
        .and_then(|outcome| outcome.result.as_ref().err())
    {
        col = col.push(l.label(crate::errors::human_failure(failure), 12.0, p.red));
    }
    let answer: Element<'a, Message> = if let Some(pending) = cx.model.pending_for(target) {
        let text = match pending.state {
            client_state::view::PendingState::InFlight => "Answering…",
            client_state::view::PendingState::Queued => "Answer waiting to send",
            client_state::view::PendingState::Uncertain => "Waiting for confirmation",
            client_state::view::PendingState::Conflict(_) => {
                "The answer conflicts with a newer change"
            }
        };
        l.label(text, 12.0, p.muted).into()
    } else if !cx.connected {
        l.label("Connect hn-code to answer", 12.0, p.faint).into()
    } else {
        match cx.layers.approval_draft(key) {
            Some(Draft::Remember(d)) => cx.layers.inline_widget(remember_editor(cx, key, d)),
            Some(Draft::Deny(reason)) => cx.layers.inline_widget(deny_editor(cx, key, reason)),
            None => {
                let mut actions = vec![Action::new(
                    "Approve",
                    ActionKind::Primary,
                    ActionState::Enabled(msg(ApprovalMsg::Approve(key))),
                )];
                actions.push(Action::new(
                    "Deny…",
                    ActionKind::Danger,
                    ActionState::Enabled(msg(ApprovalMsg::DenyOpen(key))),
                ));
                if let Some(rule) = call.suggested_rule() {
                    let label = "Approve & remember…";
                    actions.push(
                        Action::new(
                            label,
                            ActionKind::Secondary,
                            ActionState::Enabled(msg(ApprovalMsg::Remember(key))),
                        )
                        .tip(Tip::new(rule_text(&rule.matcher))),
                    );
                }
                ActionBar::new(l, Line::new(l, ""), actions).into()
            }
        }
    };
    col = col.push(answer);
    let body = container(col)
        .width(Fill)
        .padding([Spacing::Md.pixels(), Spacing::Md.pixels()])
        .style(theme::bordered(p, theme::alpha(p.amber, 0.10), 10.0));
    crate::app::layers::item_gate(
        body.into(),
        format!(
            "approval:{}:{}:{}",
            cx.session.master(),
            cx.session.id(),
            a.id
        ),
    )
}

/// A tooltip naming what a suggested matcher allows.
const fn rule_text(m: &RuleMatcher) -> &'static str {
    match m {
        RuleMatcher::ArgvPrefix(_) => "Also allow this command later",
        RuleMatcher::PathGlob(_) => "Also allow this path later",
        RuleMatcher::Any => "Also allow this tool later",
    }
}
