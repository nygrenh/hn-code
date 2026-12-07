//! Notifications from the attention feed: bounded toasts and optional desktop
//! notifications while the window is unfocused.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{ApprovalCardState, Notification, NotifyKind, Q};
use iced::{Subscription, Task, window};

use crate::app::{App, Message};
use crate::errors::human_turn_failure;
use crate::model::Model;
use crate::settings::Settings;

#[cfg(test)]
pub(crate) use os::command as desktop_command;
pub(crate) use view::view;

mod os;
mod view;

/// Toasts shown at once; the oldest is dropped first.
pub(crate) const MAX_TOASTS: usize = 4;

/// Identifies a toast for dismissal.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ToastId(u64);

/// Notification events.
#[derive(Clone, Debug)]
pub(crate) enum NotifyMsg {
    /// Removes a toast.
    Dismiss(ToastId),
    /// Opens a toast's session and dismisses it.
    Open(ToastId),
    /// The window gained (`true`) or lost focus.
    Focus(bool),
}

/// Whether a toast asks the user to act.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Urgency {
    /// An approval is waiting.
    Action,
    /// Something finished or failed.
    Info,
}

/// One shown notification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Toast {
    /// Its id.
    pub(crate) id: ToastId,
    /// The notification it shows.
    pub(crate) note: Notification,
    /// One-line text.
    pub(crate) text: String,
    /// Whether it asks for action.
    pub(crate) urgency: Urgency,
}

impl Toast {
    /// The session it concerns.
    pub(crate) const fn session(&self) -> Q<SessionId> {
        self.note.session
    }
}

/// One-line text and urgency of `n`, titled from `model`.
pub(crate) fn describe(n: &Notification, model: &Model) -> (String, Urgency) {
    let title = model
        .row(n.session)
        .map(|r| r.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or("a session");
    match &n.kind {
        NotifyKind::AwaitingApproval { tool, .. } => {
            (format!("{tool} needs approval in {title}"), Urgency::Action)
        }
        NotifyKind::TurnFinished { .. } => (format!("Turn finished in {title}"), Urgency::Info),
        NotifyKind::TurnFailed { class, .. } => (
            format!("Turn failed in {title}. {}", human_turn_failure(*class)),
            Urgency::Info,
        ),
        NotifyKind::Interrupted { .. } => {
            (format!("Work was interrupted in {title}"), Urgency::Info)
        }
        _ => (format!("Update in {title}"), Urgency::Info),
    }
}

/// The shown toasts, oldest first, and whether the window has focus.
#[derive(Clone, Debug)]
pub(crate) struct Notifier {
    shown: Vec<Toast>,
    next: u64,
    focused: bool,
}

impl Default for Notifier {
    fn default() -> Self {
        Self {
            shown: Vec::new(),
            next: 0,
            focused: true,
        }
    }
}

impl Notifier {
    /// Shows `n`; an identical shown notification is not repeated, and the
    /// oldest is dropped beyond [`MAX_TOASTS`].
    pub(crate) fn push(&mut self, n: &Notification, model: &Model) {
        if self.shown.iter().any(|t| t.note == *n) {
            return;
        }
        let (text, urgency) = describe(n, model);
        self.next = self.next.saturating_add(1);
        let id = ToastId(self.next);
        self.shown.push(Toast {
            id,
            note: n.clone(),
            text,
            urgency,
        });
        if self.shown.len() > MAX_TOASTS {
            self.shown.remove(0);
        }
    }

    /// Removes one toast.
    pub(crate) fn dismiss(&mut self, id: ToastId) -> Option<Toast> {
        let at = self.shown.iter().position(|t| t.id == id)?;
        Some(self.shown.remove(at))
    }

    /// Drops approval toasts whose approval `model` shows resolved.
    pub(crate) fn drop_answered(&mut self, model: &Model) {
        self.shown.retain(|t| {
            let NotifyKind::AwaitingApproval { approval, .. } = &t.note.kind else {
                return true;
            };
            let resolved = model.transcript(t.session()).is_some_and(|view| {
                view.turns.iter().any(|turn| {
                    turn.tool_calls().any(|call| {
                        call.approval.as_ref().is_some_and(|a| {
                            a.id == *approval && matches!(a.state, ApprovalCardState::Resolved(_))
                        })
                    })
                })
            });
            !resolved
        });
    }

    /// The shown toasts, oldest first.
    pub(crate) fn shown(&self) -> &[Toast] {
        &self.shown
    }

    /// Whether the window has focus, as last reported.
    #[cfg(test)]
    pub(crate) const fn focused(&self) -> bool {
        self.focused
    }
}

/// Whether a desktop notification is sent: enabled and the window unfocused.
pub(crate) const fn wants_desktop(settings: &Settings, focused: bool) -> bool {
    settings.desktop_notify && !focused
}

/// Window focus changes.
pub(crate) fn focus_events() -> Subscription<Message> {
    iced::event::listen_with(|event, _, _| match event {
        iced::Event::Window(window::Event::Focused) => {
            Some(Message::Notify(NotifyMsg::Focus(true)))
        }
        iced::Event::Window(window::Event::Unfocused) => {
            Some(Message::Notify(NotifyMsg::Focus(false)))
        }
        _ => None,
    })
}

impl App {
    /// Presents a runtime notification as configured.
    pub(crate) fn notification(&mut self, n: &Notification) -> Task<Message> {
        let desktop = wants_desktop(&self.settings, self.notify.focused);
        let text = desktop.then(|| describe(n, &self.model).0);
        if self.settings.toasts {
            self.notify.push(n, &self.model);
        }
        match text {
            Some(text) => os::send(text),
            None => Task::none(),
        }
    }

    /// Applies a notification event.
    pub(crate) fn notify_update(&mut self, msg: NotifyMsg) {
        match msg {
            NotifyMsg::Dismiss(id) => drop(self.notify.dismiss(id)),
            NotifyMsg::Open(id) => {
                if let Some(toast) = self.notify.dismiss(id) {
                    self.switch_to(toast.session());
                    self.open_active();
                }
            }
            NotifyMsg::Focus(focused) => self.notify.focused = focused,
        }
    }
}
