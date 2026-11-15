//! Notification toasts from the attention feed, bounded and dismissable.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{Notification, NotifyKind, Q};
use iced::widget::{Space, button, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::model::Model;
use crate::theme;
use crate::ui::{Look, MEDIUM};

pub(crate) use activity::activity;

mod activity;

/// Toasts shown at once; the oldest is dropped first.
pub(crate) const MAX_TOASTS: usize = 4;

/// Identifies a toast for dismissal.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ToastId(u64);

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
    /// The session it concerns.
    pub(crate) session: Q<SessionId>,
    /// One-line text.
    pub(crate) text: String,
    /// Whether it asks for action.
    pub(crate) urgency: Urgency,
}

/// The shown toasts, oldest first.
#[derive(Clone, Debug, Default)]
pub(crate) struct Toasts {
    shown: Vec<Toast>,
    next: u64,
}

impl Toasts {
    /// Shows `n`, titled from `model`; drops the oldest beyond [`MAX_TOASTS`].
    pub(crate) fn push(&mut self, n: &Notification, model: &Model) -> ToastId {
        let title = model
            .row(n.session)
            .map(|r| r.title.as_str())
            .filter(|t| !t.is_empty())
            .unwrap_or("a session");
        let (text, urgency) = match &n.kind {
            NotifyKind::AwaitingApproval { tool, .. } => {
                (format!("{tool} needs approval in {title}"), Urgency::Action)
            }
            NotifyKind::TurnFinished { .. } => (format!("Turn finished in {title}"), Urgency::Info),
            NotifyKind::TurnFailed { class, .. } => {
                (format!("Turn failed in {title} ({class})"), Urgency::Info)
            }
            NotifyKind::Interrupted { .. } => {
                (format!("Work was interrupted in {title}"), Urgency::Info)
            }
            _ => (format!("Update in {title}"), Urgency::Info),
        };
        self.next = self.next.saturating_add(1);
        let id = ToastId(self.next);
        self.shown.push(Toast {
            id,
            session: n.session,
            text,
            urgency,
        });
        if self.shown.len() > MAX_TOASTS {
            self.shown.remove(0);
        }
        id
    }

    /// Removes one toast.
    pub(crate) fn dismiss(&mut self, id: ToastId) -> Option<Toast> {
        let at = self.shown.iter().position(|t| t.id == id)?;
        Some(self.shown.remove(at))
    }

    /// The shown toasts, oldest first.
    pub(crate) fn shown(&self) -> &[Toast] {
        &self.shown
    }
}

/// The toast stack, bottom right; `None` when empty.
pub(crate) fn view<'a>(toasts: &'a Toasts, l: Look) -> Option<Element<'a, Message>> {
    let p = l.pal;
    if toasts.shown().is_empty() {
        return None;
    }
    let cards = toasts.shown().iter().map(|t| {
        let tone = match t.urgency {
            Urgency::Action => p.amber,
            Urgency::Info => p.accent,
        };
        let open = button(
            row![
                icon(Icon::Alert, 14.0, tone),
                l.label(t.text.as_str(), 12.5, p.text).font(MEDIUM)
            ]
            .spacing(8)
            .align_y(Center),
        )
        .padding([4, 6])
        .style(theme::ghost(p, false, theme::R_SM))
        .on_press(Message::OpenToast(t.id));
        let close = l.icon_btn(Icon::X, 12.0, false, Message::DismissToast(t.id));
        container(row![open, Space::new().width(Fill), close].align_y(Center))
            .width(340)
            .padding([6, 8])
            .style(theme::bordered(p, p.raised, 10.0))
            .into()
    });
    Some(
        container(column(cards).spacing(8))
            .width(Fill)
            .height(Fill)
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Bottom)
            .padding([48, 20])
            .into(),
    )
}
