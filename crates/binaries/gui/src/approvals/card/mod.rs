//! The inline approval card and the resolved line under a tool call.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::IconSize;

use crate::theme::{Radius, Type};

use crate::ui::Spacing;

use client_present::ApprovalAnswer;
use client_state::re_exports::SessionId;
use client_state::view::{ApprovalView, ContentView, Q, ToolCallView};
use iced::widget::{column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::conversation::tool::PREVIEW_ROWS;
use crate::icons::{Icon, icon};
use crate::model::Model;
use crate::theme;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, ApprovalCard, CodeBlock, Ctx, DiffView, Field,
    FieldState, Line, Tip,
};

use super::{ApprovalMsg, Draft, Exact, RuleChoice, exact::MAX_ROWS};

mod change;

/// What a card needs besides the approval.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CardCx<'a> {
    pub(crate) look: Ctx,
    pub(crate) session: Q<SessionId>,
    pub(crate) layers: &'a crate::app::LayerStack,
    pub(crate) model: &'a Model,
    pub(crate) approvals: &'a super::ApprovalsUi,
    /// Expanded rows.
    pub(crate) toggled: &'a std::collections::HashSet<crate::conversation::keys::RowKey>,
    /// Whether intents reach a runtime.
    pub(crate) connected: bool,
}

fn msg(m: ApprovalMsg) -> Message {
    Message::Approval(m)
}

fn remember_editor<'a>(
    cx: CardCx<'a>,
    key: super::Key,
    choice: &'a RuleChoice,
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let kinds = crate::ui::choice(
        l,
        choice.offers().iter().enumerate().map(|(index, rule)| {
            crate::ui::Choice::new(
                client_present::remember_label(rule),
                ActionState::Enabled(msg(ApprovalMsg::PickRule(key, index))),
            )
        }),
        Some(choice.picked()),
    );
    let col = column![
        l.label(client_present::remember_heading(), Type::Small, p.muted),
        container(kinds)
            .padding(l.space(Spacing::Xxs))
            .style(theme::bordered(p, p.raised, l.radius(Radius::Md))),
    ]
    .spacing(l.space(Spacing::Sm));
    col.push(ActionBar::new(
        l,
        Line::new(l, ""),
        [
            Action::new(
                client_present::approval_answer(client_present::ApprovalAnswer::ThisSession),
                ActionKind::Primary,
                ActionState::Enabled(msg(ApprovalMsg::ApproveRemembered(key))),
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

/// The change, the long command or the preview marked incomplete.
fn arguments<'a>(
    cx: CardCx<'a>,
    key: super::Key,
    call: &ToolCallView,
    preview: Option<Element<'a, Message>>,
    expand: crate::conversation::keys::RowKey,
) -> (String, Option<Element<'a, Message>>) {
    let l = cx.look;
    let subject = client_present::tool_subject(call);
    let summary = call
        .approval
        .as_ref()
        .and_then(|a| a.proposed_diff.as_ref());
    if let Some(shown) = summary.and_then(|diff| change::view(cx, key, diff, expand)) {
        return (shown.path.unwrap_or(subject), Some(shown.body));
    }
    let (subject, body) = whole_arguments(cx, key, call, preview, expand);
    let caption = change::missing(cx, key, call, summary.is_some());
    let body = match (caption, body) {
        (Some(caption), Some(body)) => {
            let both = column![caption, body].spacing(l.space(Spacing::Xs));
            Some(both.into())
        }
        (caption, body) => caption.or(body),
    };
    (subject, body)
}

/// The arguments in full, or as much as is held.
fn whole_arguments<'a>(
    cx: CardCx<'a>,
    key: super::Key,
    call: &ToolCallView,
    preview: Option<Element<'a, Message>>,
    expand: crate::conversation::keys::RowKey,
) -> (String, Option<Element<'a, Message>>) {
    let l = cx.look;
    let p = l.pal;
    let subject = client_present::tool_subject(call);
    if matches!(call.args, ContentView::Inline(_)) {
        return (subject, preview);
    }
    let caption = |text: &'static str, color| crate::ui::para(l, text, Type::Small, color);
    let Some(Exact::Ready(exact)) = cx.approvals.exact(key) else {
        let shown = call
            .approval
            .as_ref()
            .map_or("", |a| a.args_preview.as_str());
        let id = format!("approval-preview:{}:{}", key.0.id(), key.1);
        let failed = matches!(cx.approvals.exact(key), Some(Exact::Failed));
        let state = if failed {
            row![
                caption(client_present::args_unavailable(), p.red),
                Action::new(
                    "Try again",
                    ActionKind::Ghost,
                    ActionState::Enabled(msg(ApprovalMsg::ReadExact(key))),
                )
                .view(l)
            ]
        } else {
            row![caption(client_present::fetching_args(), p.muted)]
        };
        let body = column![
            caption(client_present::incomplete_args(), p.amber),
            CodeBlock::new(l, shown, id)
                .fold(cx.toggled.contains(&expand), Message::ToggleRow(expand)),
            state.spacing(l.space(Spacing::Sm)).align_y(Center).wrap(),
        ]
        .spacing(l.space(Spacing::Xs));
        return (subject, Some(body.into()));
    };
    let open = cx.toggled.contains(&expand);
    let mut body = column![].spacing(l.space(Spacing::Xs));
    if !exact.change.is_empty() {
        let view = DiffView::new(&exact.change);
        body = body.push(if open {
            view.view(l)
        } else {
            view.limit(PREVIEW_ROWS, Message::ToggleRow(expand)).view(l)
        });
    } else if !exact.text.is_empty() {
        let id = format!("approval-args:{}:{}", key.0.id(), key.1);
        body = body.push(
            CodeBlock::new(l, std::sync::Arc::clone(&exact.text), id)
                .fold(open, Message::ToggleRow(expand)),
        );
    }
    if exact.hidden > 0 {
        let caption = format!("Showing the first {MAX_ROWS} lines");
        body = body.push(cut_note(l, caption, &exact.whole));
    }
    let bare = exact.change.is_empty() && exact.text.is_empty();
    (exact.subject.clone(), (!bare).then(|| body.into()))
}

/// Says that a text is cut and offers a copy of all of it.
fn cut_note<'a>(l: Ctx, caption: String, whole: &std::sync::Arc<str>) -> Element<'a, Message> {
    row![
        l.label(caption, Type::Small, l.pal.muted),
        Action::new(
            "Copy all",
            ActionKind::Ghost,
            ActionState::Enabled(Message::CopyText(std::sync::Arc::clone(whole))),
        )
        .view(l)
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center)
    .wrap()
    .into()
}

/// The card of a pending approval: what is asked, a preview of the change, then Allow once, Allow for this session, Don't allow.
pub(crate) fn card<'a>(
    cx: CardCx<'a>,
    call: &'a ToolCallView,
    a: &'a ApprovalView,
    preview: Option<Element<'a, Message>>,
    line: Option<String>,
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    crate::perf::count(|c| c.approval_cards += 1);
    let key = (cx.session, a.id);
    let kind = client_present::tool_kind(&call.tool);
    let expand = crate::conversation::keys::RowKey {
        session: cx.session,
        row: crate::conversation::keys::RowId::ToolMore(call.id),
    };
    let (subject, preview) = arguments(cx, key, call, preview, expand);
    let folder = match (&call.args, cx.approvals.exact(key)) {
        (ContentView::Inline(args), _) => client_present::args_folder(&call.tool, args),
        (_, Some(Exact::Ready(exact))) => exact.folder.clone(),
        _ => None,
    };
    let allowed = |message| match cx.approvals.unread(key, call) {
        Some(why) => ActionState::Disabled(client_present::Wording::label(why)),
        None => ActionState::Enabled(msg(message)),
    };
    let detail = if subject.is_empty() && preview.is_none() {
        a.args_preview.clone()
    } else {
        subject
    };
    let words = |answer| client_present::approval_answer(answer);
    let target = super::target(key);
    let mut note: Vec<Element<'a, Message>> = Vec::new();
    if let Some(failure) = cx
        .model
        .outcome_for(target)
        .and_then(|outcome| outcome.result.as_ref().err())
    {
        note.push(
            l.label(crate::errors::human_failure(failure), Type::Small, p.red)
                .into(),
        );
    }
    let editing = cx.layers.approval_draft(key).is_some();
    let quiet = |text: String| l.label(text, Type::Small, p.muted).into();
    let (allow, deny) = if let Some(pending) = cx.model.pending_for(target) {
        note.push(quiet(super::pending_text(&pending.state).to_owned()));
        (Vec::new(), None)
    } else if let Some(answer) = super::answer(cx.model, key) {
        note.push(quiet(super::answer_text(cx.model, cx.session, answer)));
        (Vec::new(), None)
    } else if !cx.connected {
        note.push(
            l.label("Connect hn-code to answer", Type::Small, p.faint)
                .into(),
        );
        (Vec::new(), None)
    } else {
        match cx.layers.approval_draft(key) {
            Some(Draft::Remember(d)) => {
                note.push(cx.layers.inline_widget(remember_editor(cx, key, d)));
                (Vec::new(), None)
            }
            Some(Draft::Deny(reason)) => {
                note.push(cx.layers.inline_widget(deny_editor(cx, key, reason)));
                (Vec::new(), None)
            }
            None => {
                let mut allow = vec![
                    Action::new(
                        words(ApprovalAnswer::Once),
                        ActionKind::Primary,
                        allowed(ApprovalMsg::Approve(key)),
                    )
                    .id(super::allow_id(key)),
                ];
                if let Some(rule) = call.suggested_rule() {
                    allow.push(
                        Action::new(
                            words(ApprovalAnswer::ThisSession),
                            ActionKind::Secondary,
                            allowed(ApprovalMsg::Remember(key)),
                        )
                        .tip(Tip::new(client_present::remember_label(&rule))),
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
    .allow(allow);
    if !note.is_empty() {
        card = card.note(column(note).spacing(l.space(Spacing::Sm)));
    }
    if !detail.is_empty() {
        card = card.detail(detail);
    }
    if let Some(line) = line {
        card = card.reason(line);
    }
    if let Some(folder) = folder {
        card = card.place(folder);
    }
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
