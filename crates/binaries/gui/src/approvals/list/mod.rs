//! The top bar badge and the Activity pane: approvals waiting on any master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::{AttentionEntry, AttentionState, TurnState, TurnView};
use iced::widget::{column, container};
use iced::{Element, Fill};

use crate::app::{App, Message};
use crate::dock::Pane;
use crate::icons::Icon;
use crate::ui::{Action, ActionKind, ActionState, Ctx, ListRow, Tip};

use super::{ActivityAnswer, ApprovalMsg, Key};

/// The badge text for `n` waiting approvals.
pub(crate) fn badge_text(n: usize) -> String {
    if n == 1 {
        "1 approval".to_owned()
    } else {
        format!("{n} approvals")
    }
}

/// What waits in Activity: `2 approvals, 1 plan, 1 question`.
pub(crate) fn waiting_text(approvals: usize, plans: usize, questions: usize) -> String {
    let plans = (plans > 0).then(|| client_present::plural(plans as u64, "plan", "plans"));
    let questions =
        (questions > 0).then(|| client_present::plural(questions as u64, "question", "questions"));
    let approvals = (approvals > 0).then(|| badge_text(approvals));
    let words: Vec<_> = approvals
        .into_iter()
        .chain(plans)
        .chain(questions)
        .collect();
    words.join(", ")
}

fn entry<'a>(app: &'a App, l: Ctx, e: &'a AttentionEntry) -> Option<Element<'a, Message>> {
    let p = l.pal;
    let transcript = app.model.transcript(e.session);
    let (headline, detail) = match &e.state {
        AttentionState::AwaitingApproval {
            tool,
            args_preview,
            count,
            ..
        } => {
            let subject = client_present::args_subject(tool, args_preview);
            let more = (*count > 1).then(|| client_present::waiting_for_approval(*count));
            // The folder comes first, where a long command cannot push it out of sight.
            let folder = client_present::args_folder(tool, args_preview);
            let subject = Some(subject).filter(|subject| !subject.is_empty());
            let call: Vec<_> = folder.into_iter().chain(subject).collect();
            let more = more.map(|more| {
                if call.is_empty() {
                    more
                } else {
                    format!(" ({more})")
                }
            });
            let detail = call.join(": ") + &more.unwrap_or_default();
            (
                client_present::approval_question(client_present::tool_kind(tool)),
                Some(detail),
            )
        }
        AttentionState::AwaitingChoice { new_model, .. } => (
            client_present::choice_waiting(),
            Some(client_present::choice_reason(new_model)),
        ),
        AttentionState::PlanReady { title, .. } => {
            (client_present::plan_ready(), Some(title.clone()))
        }
        AttentionState::TurnFailed { turn, class } => (
            "Work failed",
            Some(turn_detail(
                transcript.and_then(|view| view.turn(*turn)),
                Some(crate::errors::human_turn_failure(*class)),
            )),
        ),
        AttentionState::Interrupted { item, effects } => {
            let finished = transcript
                .and_then(|view| view.turns.iter().find(|turn| turn.item_id == *item))
                .map(AsRef::as_ref);
            let details = turn_detail(finished, None);
            let detail = if details.is_empty() {
                crate::errors::wording_text(client_present::effects(*effects))
            } else {
                details
            };
            ("Work was interrupted", Some(detail))
        }
        AttentionState::TurnFinished { turn } => {
            let details = turn_detail(transcript.and_then(|view| view.turn(*turn)), None);
            ("Work finished", (!details.is_empty()).then_some(details))
        }
        AttentionState::None
            if e.resolved.is_some_and(|resolved| {
                super::answer(&app.model, (e.session, resolved.approval)).is_some()
            }) =>
        {
            ("Approval resolved", None)
        }
        AttentionState::None => return None,
        AttentionState::Unknown(_) => (
            "Session update needs attention",
            Some("Update hn-code to read the reported state".into()),
        ),
    };
    let title = app.model.row(e.session).map_or_else(
        || "Untitled session".to_owned(),
        |r| crate::labels::session_label(&app.model, r, true),
    );
    let title = crate::labels::with_master(&app.model, e.session.master(), title);
    let open = Action::new(
        "Open session",
        ActionKind::Secondary,
        ActionState::Enabled(Message::SelectSession(e.session)),
    )
    .id(format!(
        "attention-open:{}:{}",
        e.session.master(),
        e.session.id()
    ));
    let mut actions = vec![open];
    let (approval, feedback) = match &e.state {
        AttentionState::AwaitingApproval {
            approval,
            tool,
            args_preview,
            ..
        } => {
            let key = (e.session, *approval);
            let shown = !client_present::args_subject(tool, args_preview).is_empty();
            (
                Some(*approval),
                approval_actions(app, key, shown, &mut actions),
            )
        }
        AttentionState::None
        | AttentionState::AwaitingChoice { .. }
        | AttentionState::PlanReady { .. }
        | AttentionState::TurnFailed { .. }
        | AttentionState::Interrupted { .. }
        | AttentionState::TurnFinished { .. }
        | AttentionState::Unknown(_) => {
            let feedback = e.resolved.and_then(|resolved| {
                super::answer(&app.model, (e.session, resolved.approval))
                    .map(|answer| super::answer_text(&app.model, e.session, answer))
            });
            (None, feedback)
        }
    };
    let identity = approval.map_or_else(|| e.seq.to_string(), |id| format!("approval-{id}"));
    let detail = detail.unwrap_or_default();
    if !detail.is_empty() {
        actions.push(
            Action::new(
                "Copy details",
                ActionKind::Ghost,
                ActionState::Enabled(Message::CopyText(detail.as_str().into())),
            )
            .id(format!(
                "attention-copy-details:{}:{}:{identity}",
                e.session.master(),
                e.session.id()
            )),
        );
    }
    let row = ListRow::new(l, title.clone(), actions)
        .full_title(&title)
        .status(headline, status_color(l, &e.state))
        .meta(detail);
    let row = column![
        row,
        feedback.map(|text| crate::ui::para(l, text, Type::Small, p.muted))
    ]
    .spacing(l.space(Spacing::Xxs));
    let card = container(row)
        .padding(l.space(Spacing::Xs))
        .width(Fill)
        .style(crate::theme::bordered(
            p,
            p.raised,
            l.radius(crate::theme::Radius::Md),
        ));
    Some(crate::app::layers::item_gate(
        card.into(),
        format!(
            "attention:{}:{}:{identity}",
            e.session.master(),
            e.session.id()
        ),
    ))
}

/// Amber only where the user is needed; a finished turn or answered approval is neutral.
pub(crate) fn status_color(l: Ctx, state: &AttentionState) -> iced::Color {
    let p = l.pal;
    match state {
        AttentionState::TurnFailed { .. } => p.red,
        AttentionState::AwaitingApproval { .. }
        | AttentionState::AwaitingChoice { .. }
        | AttentionState::PlanReady { .. }
        | AttentionState::Interrupted { .. }
        | AttentionState::Unknown(_) => p.amber,
        AttentionState::TurnFinished { .. } | AttentionState::None => p.faint,
    }
}

fn turn_detail(turn: Option<&TurnView>, lead: Option<String>) -> String {
    let details = turn
        .and_then(|turn| match &turn.state {
            TurnState::Finished(finish) => Some(crate::errors::ending_lines(finish).1),
            TurnState::Running { .. } => None,
        })
        .unwrap_or_default();
    crate::errors::sentences(lead.into_iter().chain(details))
}

/// `shown` when the row says what the call acts on; without it only refusing is safe.
fn approval_actions(app: &App, key: Key, shown: bool, actions: &mut Vec<Action>) -> Option<String> {
    let target = super::target(key);
    if let Some(answer) = super::answer(&app.model, key) {
        return Some(super::answer_text(&app.model, key.0, answer));
    }
    if let Some(pending) = app.model.pending_for(target) {
        return Some(super::pending_text(&pending.state).into());
    }
    for (label, kind, answer) in [
        ("Approve", ActionKind::Primary, ActivityAnswer::Approve),
        ("Deny", ActionKind::Danger, ActivityAnswer::Deny),
    ] {
        let blind = !shown && matches!(answer, ActivityAnswer::Approve);
        let state = if blind {
            ActionState::Disabled(client_present::Wording::label(
                "Open the session to see what it does",
            ))
        } else if app.sink.is_some() {
            ActionState::Enabled(Message::Approval(ApprovalMsg::Activity(key, answer)))
        } else {
            ActionState::Disabled(client_present::Wording::label("Connect hn-code to answer"))
        };
        let (session, approval) = key;
        let id = format!(
            "attention-{label}:{}:{}:{approval}",
            session.master(),
            session.id()
        );
        actions.push(Action::new(label, kind, state).id(id));
    }
    app.model.outcome_for(target).and_then(|outcome| {
        outcome
            .result
            .as_ref()
            .err()
            .map(crate::errors::human_failure)
    })
}

/// Whether an entry waits on the person, as opposed to being history.
const fn needs_you(state: &AttentionState) -> bool {
    matches!(
        state,
        AttentionState::AwaitingApproval { .. }
            | AttentionState::AwaitingChoice { .. }
            | AttentionState::PlanReady { .. }
            | AttentionState::TurnFailed { .. }
            | AttentionState::Interrupted { .. }
            | AttentionState::Unknown(_)
    )
}

/// The Activity pane body: what needs you, then what finished.
pub(crate) fn list<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let mut sections = column![]
        .spacing(l.space(Spacing::Md))
        .padding(l.space(Spacing::Sm));
    let mut any = false;
    for (title, urgent) in [("Needs you", true), ("Earlier", false)] {
        let rows: Vec<_> = app
            .model
            .attention
            .entries
            .iter()
            .filter(|e| needs_you(&e.state) == urgent)
            .filter_map(|e| entry(app, l, e))
            .collect();
        if rows.is_empty() {
            continue;
        }
        any = true;
        sections = sections.push(
            column![
                l.label(title, Type::Caption, p.muted)
                    .font(crate::ui::MEDIUM),
                column(rows).spacing(l.space(Spacing::Sm))
            ]
            .spacing(l.space(Spacing::Sm)),
        );
    }
    if !any {
        return container(
            column![
                l.label("Nothing needs your attention", Type::Body, p.text),
                l.label(
                    "Approvals and finished work from all sessions appear here.",
                    Type::Small,
                    p.faint
                ),
            ]
            .spacing(l.space(Spacing::Xs))
            .align_x(iced::Center),
        )
        .center(Fill)
        .into();
    }
    crate::ui::Scroll::new(l, sections).height(Fill).into()
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn only_waiting_states_need_the_person() {
        assert!(needs_you(&AttentionState::Unknown(1)));
        assert!(!needs_you(&AttentionState::None));
    }

    #[test]
    fn cleared_attention_is_filtered_but_unknown_attention_is_visible() {
        let model = crate::demo::model().unwrap();
        let app = App::new(model, crate::persist::UiState::default(), true, None);
        let session = app.active.unwrap();
        let project = *app.model.list.projects.first().unwrap().id.id();
        let mut item = AttentionEntry {
            session,
            project,
            seq: 1,
            at: client_state::re_exports::Timestamp::now().unwrap(),
            state: AttentionState::None,
            resolved: None,
        };
        assert!(entry(&app, app.view_ctx(), &item).is_none());
        item.state = AttentionState::Unknown(27);
        assert!(entry(&app, app.view_ctx(), &item).is_some());
    }
}
