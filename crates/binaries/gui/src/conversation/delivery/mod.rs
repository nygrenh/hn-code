//! Local sends awaiting delivery, and the recovery copies still held here.
use crate::prelude::*;

use crate::theme::Type;

use std::collections::BTreeMap;

use client_state::re_exports::SessionId;
use client_state::view::{
    ConflictResolution, DraftFailure, FailedDraft, IntentFailure, IntentId, OutboxRow, OutboxState,
    Q, SendPreview,
};
use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::queue::QueueMsg;
use crate::ui::{Action, ActionBar, ActionKind, ActionState, Ctx, Line, Spacing, para};

#[cfg(test)]
mod tests;

#[derive(Debug, Default)]
struct DeliveryRow<'a> {
    provisional: Option<&'a OutboxRow>,
    recovery: Option<&'a FailedDraft>,
}

fn delivery_rows<'a>(
    session: Q<SessionId>,
    outbox: impl IntoIterator<Item = &'a OutboxRow>,
    drafts: impl IntoIterator<Item = &'a FailedDraft>,
) -> BTreeMap<IntentId, DeliveryRow<'a>> {
    let mut rows = BTreeMap::<_, DeliveryRow<'_>>::new();
    for row in outbox
        .into_iter()
        .filter(|row| row.session == Some(*session.id()) && row.send_preview.is_some())
    {
        rows.entry(row.intent).or_default().provisional = Some(row);
    }
    for draft in drafts {
        rows.entry(draft.intent).or_default().recovery = Some(draft);
    }
    rows
}

impl DeliveryRow<'_> {
    fn preview(&self) -> Option<&str> {
        if self.recovery.is_some() {
            return None;
        }
        match self.provisional?.send_preview.as_ref()? {
            SendPreview::Unsent(text) => Some(text.as_str()),
            SendPreview::StatusOnly => None,
        }
    }

    fn status(&self) -> String {
        if let Some(recovery) = self.recovery {
            return match &recovery.failure {
                DraftFailure::Failed(failure) => crate::errors::human_failure(failure),
                DraftFailure::Uncertain => {
                    "Delivery is unconfirmed. The message may still be sent.".into()
                }
                DraftFailure::Conflict(problem) => {
                    crate::errors::human_failure(&IntentFailure::Conflict(problem.clone()))
                }
            };
        }
        let Some(outbox) = self.provisional else {
            return String::new();
        };
        match outbox.state {
            OutboxState::Pending if matches!(outbox.send_preview, Some(SendPreview::Unsent(_))) => {
                "Message preview · waiting to send".into()
            }
            OutboxState::Pending => "Message waiting to retry".into(),
            OutboxState::Sent => "Sending message…".into(),
            OutboxState::Uncertain => "Waiting for message confirmation".into(),
            OutboxState::Conflict => outbox.conflict.as_ref().map_or_else(
                || "Message conflicts with a newer change".into(),
                |problem| crate::errors::human_failure(&IntentFailure::Conflict(problem.clone())),
            ),
        }
    }

    fn actions(&self, app: &App, session: Q<SessionId>, id: IntentId) -> Vec<Action> {
        let mut actions = Vec::new();
        let connected = |message| {
            if app.sink.is_some() {
                ActionState::Enabled(message)
            } else {
                ActionState::Disabled(client_present::Wording::label("Connect hn-code first"))
            }
        };
        let action_id = |action| {
            format!(
                "{action}:{}:{}:{}",
                session.master(),
                session.id(),
                id.get()
            )
        };
        if let Some(recovery) = self.recovery {
            actions.push(
                Action::new(
                    "Copy message",
                    ActionKind::Secondary,
                    ActionState::Enabled(Message::CopyText(recovery.text.to_string().into())),
                )
                .id(action_id("copy-failed-draft")),
            );
            let copy = if app.input.text().is_empty() {
                ActionState::Enabled(Message::RestoreDraft { session, draft: id })
            } else {
                ActionState::Disabled(client_present::Wording::label(
                    "Clear the composer before restoring this message",
                ))
            };
            actions.push(
                Action::new("Copy to composer", ActionKind::Secondary, copy)
                    .id(action_id("restore-failed-draft")),
            );
            actions.push(
                Action::new(
                    "Discard copy",
                    ActionKind::Ghost,
                    connected(Message::DiscardDraft { session, draft: id }),
                )
                .id(action_id("discard-failed-draft")),
            );
        }
        if self
            .provisional
            .is_some_and(|outbox| outbox.state == OutboxState::Conflict)
        {
            for (label, resolution) in [
                ("Rebase", ConflictResolution::Rebase),
                ("Discard change", ConflictResolution::Discard),
            ] {
                actions.push(
                    Action::new(
                        label,
                        ActionKind::Secondary,
                        connected(Message::Queue(QueueMsg::Resolve {
                            master: session.master(),
                            intent: id,
                            resolution,
                        })),
                    )
                    .id(action_id(label)),
                );
            }
        }
        actions
    }
}

pub(super) fn view(app: &App, l: Ctx, session: Q<SessionId>) -> Option<Element<'static, Message>> {
    let outbox = app
        .model
        .snapshot
        .master(session.master())
        .map(client_runtime::MasterSnapshot::outbox)
        .unwrap_or_default();
    let rows = delivery_rows(session, outbox, app.model.failed_drafts(session));
    if rows.is_empty() {
        return None;
    }
    let mut rendered: Vec<Element<'static, Message>> = rows
        .into_iter()
        .map(|(id, delivery)| {
            let actions = delivery.actions(app, session, id);
            let body = column![
                delivery
                    .preview()
                    .map(|text| para(l, text.to_owned(), Type::Body, l.pal.text)),
                para(l, delivery.status(), Type::Small, l.pal.muted),
                (!actions.is_empty()).then(|| ActionBar::new(l, Line::new(l, ""), actions)),
            ]
            .spacing(l.space(Spacing::Xxs));
            crate::app::layers::item_gate(
                body.into(),
                format!(
                    "delivery:{}:{}:{}",
                    session.master(),
                    session.id(),
                    id.get()
                ),
            )
        })
        .collect();
    for recovered in app
        .workspace
        .recovered_messages
        .iter()
        .filter(|message| message.session == session && !app.recovery_is_live(message.id))
    {
        let actions = [
            Action::new(
                "Copy message",
                ActionKind::Secondary,
                ActionState::Enabled(Message::CopyRecovered(recovered.id)),
            ),
            Action::new(
                "Copy to composer",
                ActionKind::Secondary,
                if app.input.text().is_empty() {
                    ActionState::Enabled(Message::RestoreRecovered(recovered.id))
                } else {
                    ActionState::Disabled(client_present::Wording::label(
                        "Clear the composer before copying this message",
                    ))
                },
            ),
            Action::new(
                "Discard copy",
                ActionKind::Ghost,
                ActionState::Enabled(Message::DiscardRecovered(recovered.id)),
            ),
        ];
        let body = column![
            para(l, recovered.text.clone(), Type::Body, l.pal.text),
            ActionBar::new(l, Line::new(l, "Saved on this device"), actions),
        ]
        .spacing(l.space(Spacing::Xxs));
        rendered.push(crate::app::layers::item_gate(
            body.into(),
            format!("local-recovery:{}:{}", session.master(), recovered.id.get()),
        ));
    }
    let enabled = app.layers.inline().is_none();
    Some(crate::app::layers::gate(
        column(rendered).spacing(l.space(Spacing::Md)).into(),
        enabled,
    ))
}
