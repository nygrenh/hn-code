//! The inline approval card and the resolved line under a tool call.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::IconSize;

use crate::theme::{Radius, Type};

use crate::ui::Spacing;

use client_present::ApprovalAnswer;
use client_state::re_exports::SessionId;
use client_state::view::{ApprovalView, Q, RuleMatcher, ToolCallView};
use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::model::Model;
use crate::theme;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, ApprovalCard, Ctx, Field, FieldState, Line, Tip,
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
    let tool = client_present::tool_kind(d.tool());
    let offered: Vec<MatcherKind> = client_present::RememberScope::offered(tool)
        .iter()
        .map(|scope| MatcherKind::of(*scope))
        .collect();
    let kinds = crate::ui::choice(
        l,
        offered.iter().map(|kind| {
            crate::ui::Choice::new(
                kind.scope().label(tool),
                ActionState::Enabled(msg(ApprovalMsg::Matcher(key, *kind))),
            )
        }),
        offered.iter().position(|kind| *kind == d.kind),
    );
    let mut col = column![
        l.label(client_present::remember_heading(), Type::Small, p.muted),
        container(kinds)
            .padding(l.space(Spacing::Xxs))
            .style(theme::bordered(p, p.raised, l.radius(Radius::Md))),
    ]
    .spacing(l.space(Spacing::Sm));
    if let Some(value) = d.text() {
        let hint = match d.kind {
            MatcherKind::PathGlob => "src/**/*.rs",
            _ => "cargo test",
        };
        col = col.push(Field::new(
            l,
            d.kind.scope().field().unwrap_or_default(),
            hint,
            value,
            FieldState::Editable(Box::new(move |t| msg(ApprovalMsg::MatcherText(key, t)))),
        ));
    }
    let go = d.rule().map_or_else(
        || {
            ActionState::Disabled(client_present::Wording::label(
                "Fill in the field above first",
            ))
        },
        |_| ActionState::Enabled(msg(ApprovalMsg::ApproveRemembered(key))),
    );
    col.push(ActionBar::new(
        l,
        Line::new(l, ""),
        [
            Action::new(
                client_present::approval_answer(client_present::ApprovalAnswer::ThisSession),
                ActionKind::Primary,
                go,
            ),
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
                    client_present::approval_answer(client_present::ApprovalAnswer::Deny),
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
    .spacing(l.space(Spacing::Sm))
    .into()
}

/// The card of a pending approval: what is asked, a preview of the change, then Allow once, Allow for this session, Don't allow.
pub(crate) fn card<'a>(
    cx: CardCx<'a>,
    call: &'a ToolCallView,
    a: &'a ApprovalView,
    preview: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let key = (cx.session, a.id);
    let kind = client_present::tool_kind(&call.tool);
    let subject = client_present::tool_subject(call);
    let detail = if subject.is_empty() {
        a.args_preview.clone()
    } else {
        subject
    };
    let words = |answer| client_present::approval_answer(answer);
    let target = super::target(key);
    let mut note = column![].spacing(l.space(Spacing::Sm));
    if let Some(failure) = cx
        .model
        .outcome_for(target)
        .and_then(|outcome| outcome.result.as_ref().err())
    {
        note = note.push(l.label(crate::errors::human_failure(failure), Type::Small, p.red));
    }
    let editing = cx.layers.approval_draft(key).is_some();
    let quiet = |text: String| l.label(text, Type::Small, p.muted);
    let (allow, deny) = if let Some(pending) = cx.model.pending_for(target) {
        note = note.push(quiet(super::pending_text(&pending.state).to_owned()));
        (Vec::new(), None)
    } else if let Some(answer) = super::answer(cx.model, key) {
        note = note.push(quiet(super::answer_text(cx.model, cx.session, answer)));
        (Vec::new(), None)
    } else if !cx.connected {
        note = note.push(l.label("Connect hn-code to answer", Type::Small, p.faint));
        (Vec::new(), None)
    } else {
        match cx.layers.approval_draft(key) {
            Some(Draft::Remember(d)) => {
                note = note.push(cx.layers.inline_widget(remember_editor(cx, key, d)));
                (Vec::new(), None)
            }
            Some(Draft::Deny(reason)) => {
                note = note.push(cx.layers.inline_widget(deny_editor(cx, key, reason)));
                (Vec::new(), None)
            }
            None => {
                let mut allow = vec![Action::new(
                    words(ApprovalAnswer::Once),
                    ActionKind::Primary,
                    ActionState::Enabled(msg(ApprovalMsg::Approve(key))),
                )];
                if let Some(rule) = call.suggested_rule() {
                    allow.push(
                        Action::new(
                            words(ApprovalAnswer::ThisSession),
                            ActionKind::Secondary,
                            ActionState::Enabled(msg(ApprovalMsg::Remember(key))),
                        )
                        .tip(Tip::new(rule_text(&rule.matcher))),
                    );
                }
                let deny = Action::new(
                    words(ApprovalAnswer::Deny),
                    ActionKind::Secondary,
                    ActionState::Enabled(msg(ApprovalMsg::DenyOpen(key))),
                );
                (allow, Some(deny))
            }
        }
    };
    let mut card = ApprovalCard::new(
        crate::conversation::tool::icon_of(kind),
        client_present::approval_question(kind),
    )
    .detail(detail)
    .allow(allow)
    .note(note);
    // Editors need the room; the preview is for the plain question.
    if let Some(preview) = preview.filter(|_| !editing) {
        card = card.preview(preview);
    }
    if let Some(deny) = deny {
        card = card.deny(deny);
    }
    crate::app::layers::item_gate(
        card.view(l),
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
