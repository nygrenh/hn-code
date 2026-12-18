//! What the user can see right now: one definition for cards, desktop alerts and the logo.
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::Q;

use crate::app::App;
use crate::dock::Pane;

/// Whether the window has the user's attention.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Window {
    Focused,
    Away,
}

/// A place on screen an event belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Place {
    /// The conversation of a session.
    Conversation(Q<SessionId>),
    /// The Masters dialog or its connection form.
    Masters,
}

/// The user's view of the app.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Viewer {
    window: Window,
    active: Option<Q<SessionId>>,
    conversation: bool,
    masters: bool,
}

impl Viewer {
    /// Whether the user sees `place`: the window is focused and the place is shown.
    pub(crate) fn sees(&self, place: Place) -> bool {
        self.window == Window::Focused
            && match place {
                Place::Conversation(session) => self.conversation && self.active == Some(session),
                Place::Masters => self.masters,
            }
    }

    /// Whether the window has focus.
    pub(crate) fn window(&self) -> Window {
        self.window
    }

    /// A viewer in `window` with `session`'s conversation open.
    #[cfg(test)]
    pub(crate) const fn viewing(window: Window, session: Q<SessionId>) -> Self {
        Self {
            window,
            active: Some(session),
            conversation: true,
            masters: false,
        }
    }

    /// A viewer in `window` with the Masters dialog open.
    #[cfg(test)]
    pub(crate) const fn in_masters(window: Window) -> Self {
        Self {
            window,
            active: None,
            conversation: false,
            masters: true,
        }
    }

    /// A viewer in `window` with nothing in view.
    #[cfg(test)]
    pub(crate) const fn idle(window: Window) -> Self {
        Self {
            window,
            active: None,
            conversation: false,
            masters: false,
        }
    }
}

impl App {
    /// What the user sees now.
    pub(crate) fn viewer(&self) -> Viewer {
        Viewer {
            window: self.feedback.window(),
            active: self.active,
            conversation: self.workbench.is_visible(Pane::Conversation),
            masters: self.layers.masters() || self.layers.add_draft_id().is_some(),
        }
    }
}
