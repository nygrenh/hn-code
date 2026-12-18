//! Editing a sent message and resending it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{Intent, Mutation, Q};
use iced::Task;
use iced::widget::{operation, text_editor};

use crate::app::{App, Message};
use crate::conversation::branch;

use super::super::state::EditDraft;

impl App {
    pub(super) fn edit_start(&mut self, session: Q<SessionId>, turn: TurnId) -> Task<Message> {
        let text = self
            .model
            .transcript(session)
            .and_then(|view| view.turn(turn))
            .and_then(branch::opening_message);
        let Some(text) = text else {
            return Task::none();
        };
        let mut content = text_editor::Content::with_text(&text);
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.layers.set_resend(Some(EditDraft {
            session,
            turn,
            content,
            original: text,
            sending: None,
            failure: None,
        }));
        operation::focus(crate::conversation::EDIT_ID)
    }

    pub(super) fn edit_submit(&mut self) {
        let Some(edit) = self.layers.resend().filter(|edit| edit.sending.is_none()) else {
            return;
        };
        let (session, turn) = (edit.session, edit.turn);
        let markdown = edit.content.text().trim().to_owned();
        if markdown.is_empty() {
            return;
        }
        let resend = Mutation::EditAndResend {
            session,
            turn,
            markdown,
            overrides: self.turn_overrides(session),
        };
        let sent = self.try_submit(Intent::Mutate(resend));
        let sent = sent.map_err(|error| format!("The edited message was not sent. {error}"));
        let sent_ok = sent.is_ok();
        if let Some(edit) = self.layers.resend_mut() {
            (edit.sending, edit.failure) = match sent {
                Ok(id) => (Some(id), None),
                Err(text) => (None, Some(text)),
            };
        }
        if sent_ok {
            self.scroll.jump_to_end();
        }
    }
}
