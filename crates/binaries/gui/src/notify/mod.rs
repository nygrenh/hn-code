//! Notifications from the attention feed: bounded toasts and optional desktop
//! notifications while the window is unfocused.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{ApprovalCardState, Notification, NotifyKind, Q};
use iced::{Subscription, Task, window};

use crate::app::{App, Message};
use crate::dock::Pane;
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
    /// The newest notification it shows.
    pub(crate) note: Notification,
    /// How many notifications it stands for.
    pub(crate) count: u16,
}

impl Toast {
    /// The session it concerns.
    pub(crate) const fn session(&self) -> Q<SessionId> {
        self.note.session
    }
}

/// One-line text and urgency of `n`, titled from `model`.
pub(crate) fn describe(n: &Notification, model: &Model) -> (String, Urgency) {
    let title = model.row(n.session).map_or_else(
        || "Untitled session".to_owned(),
        |row| crate::labels::session_label(model, row, true),
    );
    let title = crate::labels::with_master(model, n.session.master(), title);
    let urgency = match n.kind {
        NotifyKind::AwaitingApproval { .. } => Urgency::Action,
        NotifyKind::TurnFinished { .. }
        | NotifyKind::TurnFailed { .. }
        | NotifyKind::Interrupted { .. } => Urgency::Info,
    };
    let wording = client_present::notification(n);
    let mut text = format!("{} · {title}", wording.headline);
    if let Some(detail) = wording.detail {
        text.push_str(". ");
        text.push_str(&detail);
    }
    (text, urgency)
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
    /// Shows `n`; it replaces and counts the shown toast of the same session and
    /// kind of ask, and the oldest is dropped beyond [`MAX_TOASTS`].
    pub(crate) fn push(&mut self, n: &Notification) {
        let asks = |n: &Notification| matches!(n.kind, NotifyKind::AwaitingApproval { .. });
        let mut count = 1_u16;
        self.shown.retain(|t| {
            let twin = t.note.session == n.session && asks(&t.note) == asks(n);
            if twin {
                count = count.saturating_add(t.count);
            }
            !twin
        });
        self.next = self.next.saturating_add(1);
        let id = ToastId(self.next);
        self.shown.push(Toast {
            id,
            note: n.clone(),
            count,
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
        let desktop = wants_desktop(&self.appearance.settings(), self.notify.focused);
        let text = desktop.then(|| describe(n, &self.model).0);
        // The conversation shows its own approval card, so it needs no toast.
        let in_view = self.notify.focused
            && self.active == Some(n.session)
            && self.workbench.is_visible(Pane::Conversation);
        // A finished turn is state, not news: the sidebar and Activity show it.
        let news = !matches!(n.kind, NotifyKind::TurnFinished { .. });
        if self.appearance.settings().toasts && !in_view && news {
            self.notify.push(n);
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
