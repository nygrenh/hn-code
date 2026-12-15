//! Named confirmation for irreversible delivery and connection actions.
use crate::prelude::*;

use crate::theme::Type;

use client_state::re_exports::{InviteId, MasterId, SessionId};
use client_state::view::{Intent, IntentId, OutboxState, Q};
use iced::{Element, Task};

use crate::app::{App, LayerId, Message};
use crate::persist::LocalRecoveryId;
use crate::queue;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Modal, ModalSize, Spacing};

use super::{ConfirmMsg, Confirmation};

#[cfg(test)]
mod tests;

/// A target captured at the entry point, before the user consents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Destructive {
    CancelItem(queue::Target),
    DiscardConflict(Q<IntentId>),
    DiscardFailedDraft(Q<SessionId>, IntentId),
    RevokeInvite(Q<InviteId>),
    Recovered(LocalRecoveryId),
}

impl App {
    pub(crate) fn ask_destructive(&mut self, action: Destructive) {
        if self.layers.confirmation().is_none() && action.target_name(self).is_some() {
            self.layers
                .set_confirmation(Some(Confirmation::Destructive(action)));
        }
    }

    pub(in crate::app) fn apply_destructive(&mut self, action: Destructive) -> Task<Message> {
        if action.target_name(self).is_none() {
            return Task::none();
        }
        match action {
            Destructive::CancelItem(target) => self.cancel_queue_item(target),
            Destructive::DiscardConflict(intent) => self.discard_queue_conflict(intent),
            Destructive::DiscardFailedDraft(session, draft) => {
                self.submit(Intent::DiscardFailedDraft { session, draft });
            }
            Destructive::RevokeInvite(invite) => self.revoke_invite(invite),
            Destructive::Recovered(id) => return self.discard_recovered(id),
        }
        Task::none()
    }
}

impl Destructive {
    fn target_name(self, app: &App) -> Option<String> {
        match self {
            Self::CancelItem(target) => {
                let item = &app.model.queue(target.session)?.row(target.item)?.item;
                if item.state != client_state::view::ItemState::Queued
                    || item.revision != target.revision
                {
                    return None;
                }
                let session = named_session(app, target.session);
                let preview = preview(&item.preview);
                Some(if preview.is_empty() {
                    format!("item {} in {session}", target.item)
                } else {
                    format!("“{preview}” in {session}")
                })
            }
            Self::DiscardConflict(intent) => {
                let master = intent.master();
                let session = app.model.snapshot.master(master).and_then(|snapshot| {
                    let row = snapshot
                        .outbox()
                        .iter()
                        .find(|row| row.intent == *intent.id())?;
                    Some((row.state, row.session))
                });
                let scope = match session {
                    Some((OutboxState::Conflict, Some(session))) => {
                        named_session(app, Q::new(master, session))
                    }
                    Some((OutboxState::Conflict, None)) => master_name(app, master),
                    Some(_) => return None,
                    None => {
                        let queue = app.model.queues.values().find(|view| {
                            view.session.master() == master
                                && queue::conflicts(view)
                                    .iter()
                                    .any(|row| row.intent == *intent.id())
                        })?;
                        named_session(app, queue.session)
                    }
                };
                Some(format!("change #{} on {scope}", intent.id().get()))
            }
            Self::DiscardFailedDraft(session, draft) => app
                .model
                .failed_drafts(session)
                .any(|row| row.intent == draft)
                .then(|| format!("draft #{} in {}", draft.get(), named_session(app, session))),
            Self::Recovered(id) => {
                let session = app.recovered_session(id)?;
                Some(format!(
                    "recovered message #{} in {}",
                    id.get(),
                    named_session(app, session)
                ))
            }
            Self::RevokeInvite(invite) => {
                let detail = app
                    .connection
                    .detail
                    .as_ref()
                    .filter(|detail| detail.master == invite.master())?;
                let row = detail
                    .invites
                    .as_ref()?
                    .iter()
                    .find(|row| row.id == *invite.id() && row.used_at.is_none())?;
                let label = if row.label.is_empty() {
                    format!("connection link {}", row.id)
                } else {
                    format!("the “{}” connection link", preview(&row.label))
                };
                Some(format!("{label} on {}", master_name(app, invite.master())))
            }
        }
    }

    const fn wording(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::CancelItem(_) => (
                "Cancel queued item?",
                "Cancel item",
                "The item will leave the queue.",
            ),
            Self::DiscardConflict(_) => (
                "Discard change?",
                "Discard",
                "The pending change will be removed.",
            ),
            Self::DiscardFailedDraft(..) => (
                "Discard draft?",
                "Discard",
                "The unsent message will be removed.",
            ),
            Self::Recovered(_) => (
                "Discard local copy?",
                "Discard",
                "The local recovery copy will be removed.",
            ),
            Self::RevokeInvite(_) => (
                "Revoke connection link?",
                "Revoke",
                "This connection link can no longer be used.",
            ),
        }
    }
}

pub(crate) fn named_session(app: &App, session: Q<SessionId>) -> String {
    let title = app.model.row(session).map_or_else(
        || format!("session {}", session.id()),
        |row| crate::labels::session_label(&app.model, row, true),
    );
    format!("{title} on {}", master_name(app, session.master()))
}

fn master_name(app: &App, master: MasterId) -> String {
    if let Some(row) = app.connection.entry(master) {
        row.label.clone()
    } else if let Some(row) = app.model.master(master) {
        row.label.clone()
    } else {
        master.to_string()
    }
}

fn preview(text: &str) -> String {
    const MAX_CHARS: usize = 48;
    let first = text.lines().next().unwrap_or_default().trim();
    let mut chars = first.chars();
    let mut preview: String = chars.by_ref().take(MAX_CHARS).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

pub(super) fn view(app: &App, owner: LayerId, action: Destructive, l: Ctx) -> Element<'_, Message> {
    let (heading, verb, detail) = action.wording();
    let (title, body, apply) = match action.target_name(app) {
        Some(name) => (
            heading,
            iced::widget::column![
                crate::ui::para(l, name, Type::Body, l.pal.text),
                crate::ui::para(l, detail, Type::Small, l.pal.muted),
            ]
            .spacing(l.space(Spacing::Sm)),
            ActionState::Enabled(Message::Confirm(ConfirmMsg::Apply(owner))),
        ),
        None => (
            "Item unavailable",
            iced::widget::column![crate::ui::para(
                l,
                "This item has changed.",
                Type::Small,
                l.pal.muted,
            )],
            ActionState::Disabled(client_present::Wording::label("This item has changed")),
        ),
    };
    Modal::new(
        l,
        title,
        ModalSize::Small,
        body,
        [
            Action::new(verb, ActionKind::Danger, apply),
            Action::new(
                "Go back",
                ActionKind::Secondary,
                ActionState::Enabled(Message::Confirm(ConfirmMsg::KeepEditing(owner))),
            ),
        ],
        None,
    )
    .into()
}
