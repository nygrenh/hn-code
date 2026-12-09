//! The inline approval card and the resolved line under a tool call.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{ApprovalView, Q, RuleMatcher, ToolCallView};
use iced::widget::{button, column, container, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::model::Model;
use crate::theme::{self, Pal};
use crate::ui::{Look, MEDIUM, SEMIBOLD};

use super::{ApprovalMsg, Draft, MatcherKind, RuleDraft};

/// What a card needs besides the approval.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CardCx<'a> {
    pub(crate) look: Look,
    pub(crate) session: Q<SessionId>,
    pub(crate) layers: &'a crate::app::LayerStack,
    pub(crate) model: &'a Model,
    /// Whether intents reach a runtime.
    pub(crate) connected: bool,
}

fn msg(m: ApprovalMsg) -> Message {
    Message::Approval(m)
}

fn primary<'a>(p: Pal, l: Look, label: &'a str, on: Option<Message>) -> Element<'a, Message> {
    button(l.label(label, 12.5, p.on_accent).font(MEDIUM))
        .padding([5, 14])
        .style(move |_, _| button::Style {
            background: Some(p.accent.into()),
            text_color: p.on_accent,
            border: iced::border::rounded(theme::R_SM),
            ..Default::default()
        })
        .on_press_maybe(on)
        .into()
}

fn secondary<'a>(p: Pal, l: Look, label: &'a str, on: Message) -> Element<'a, Message> {
    button(l.label(label, 12.5, p.text))
        .padding([5, 14])
        .style(theme::outline(p))
        .on_press(on)
        .into()
}

fn remember_editor<'a>(cx: CardCx<'a>, key: super::Key, d: &'a RuleDraft) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let kinds = row(MatcherKind::ALL.into_iter().map(|k| {
        let on = k == d.kind;
        button(l.label(k.label(), 12.0, if on { p.text } else { p.muted }))
            .padding([3, 10])
            .style(theme::ghost(p, on, theme::R_SM))
            .on_press(msg(ApprovalMsg::Matcher(key, k)))
            .into()
    }))
    .spacing(2);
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
            .padding(2)
            .style(theme::bordered(p, p.raised, theme::R_MD)),
    ]
    .spacing(6);
    if let Some(value) = d.text() {
        let hint = match d.kind {
            MatcherKind::PathGlob => "src/**/*.rs",
            _ => "cargo test",
        };
        col = col.push(
            text_input(hint, value)
                .on_input(move |t| msg(ApprovalMsg::MatcherText(key, t)))
                .size(l.code(12.0))
                .padding([5, 8])
                .style(theme::field(p)),
        );
    }
    let go = d.rule().map(|_| msg(ApprovalMsg::ApproveRemembered(key)));
    col.push(
        row![
            primary(p, l, "Approve & remember", go),
            secondary(p, l, "Cancel", msg(ApprovalMsg::Cancel(key))),
        ]
        .spacing(8),
    )
    .into()
}

fn deny_editor<'a>(cx: CardCx<'a>, key: super::Key, reason: &'a str) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    column![
        text_input("Reason for the model (optional)", reason)
            .on_input(move |t| msg(ApprovalMsg::DenyReason(key, t)))
            .on_submit(msg(ApprovalMsg::Deny(key)))
            .size(l.ui(12.5))
            .padding([5, 8])
            .style(theme::field(p)),
        row![
            button(l.label("Deny", 12.5, p.on_accent).font(MEDIUM))
                .padding([5, 14])
                .style(move |_, _| button::Style {
                    background: Some(p.red.into()),
                    text_color: p.on_accent,
                    border: iced::border::rounded(theme::R_SM),
                    ..Default::default()
                })
                .on_press(msg(ApprovalMsg::Deny(key))),
            secondary(p, l, "Cancel", msg(ApprovalMsg::Cancel(key))),
        ]
        .spacing(8),
    ]
    .spacing(6)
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
        .spacing(8)
        .align_y(Center)
    ]
    .spacing(8);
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
        l.label("Answer from a connected client", 12.0, p.faint)
            .into()
    } else {
        match cx.layers.approval_draft(key) {
            Some(Draft::Remember(d)) => remember_editor(cx, key, d),
            Some(Draft::Deny(reason)) => deny_editor(cx, key, reason),
            None => {
                let mut buttons = row![primary(
                    p,
                    l,
                    "Approve",
                    Some(msg(ApprovalMsg::Approve(key)))
                )]
                .spacing(8);
                if let Some(rule) = call.suggested_rule() {
                    let b = secondary(p, l, "Approve & remember…", msg(ApprovalMsg::Remember(key)));
                    let tip = rule_text(&rule.matcher);
                    buttons =
                        buttons.push(l.tip(b, tip, None, iced::widget::tooltip::Position::Top));
                }
                buttons = buttons.push(secondary(p, l, "Deny…", msg(ApprovalMsg::DenyOpen(key))));
                buttons.into()
            }
        }
    };
    col = col.push(answer);
    container(col)
        .width(Fill)
        .padding([10, 12])
        .style(theme::bordered(p, theme::alpha(p.amber, 0.10), 10.0))
        .into()
}

/// A tooltip naming what a suggested matcher allows.
const fn rule_text(m: &RuleMatcher) -> &'static str {
    match m {
        RuleMatcher::ArgvPrefix(_) => "Also allow this command later",
        RuleMatcher::PathGlob(_) => "Also allow this path later",
        RuleMatcher::Any => "Also allow this tool later",
    }
}
