//! The one routing function: where each event goes.
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::view::{Effects, NotifyKind};

use crate::app::Severity;
use crate::model::Model;
use crate::settings::DesktopPolicy;

use super::event::{AppTrouble, Event, LocalOperation, MasterTrouble};
use super::feed::Lifetime;
use super::viewer::{Place, Viewer, Window};

/// How long a passing card lives.
const PASSING_INFO: Duration = Duration::from_secs(6);
const PASSING_TROUBLE: Duration = Duration::from_secs(10);

/// Whether a card expires or waits for the user.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Urgency {
    Passing,
    Sticky,
}

/// Where an event shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Surface {
    /// Not shown.
    Nothing,
    /// Only state-derived signals show it.
    Ambient,
    /// A card in the lane.
    Toast(Urgency),
}

/// Whether an OS notification goes out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Desktop {
    Never,
    WhenAway,
}

/// The routing of one event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Delivery {
    pub(crate) surface: Surface,
    pub(crate) desktop: Desktop,
    pub(crate) tone: Severity,
}

/// Where `event` goes, given what the user sees.
pub(crate) fn route(event: &Event, viewer: &Viewer, _model: &Model) -> Delivery {
    let seen = place(event).is_some_and(|place| viewer.sees(place));
    let card = |urgency, tone| Delivery {
        surface: if seen {
            Surface::Nothing
        } else {
            Surface::Toast(urgency)
        },
        desktop: Desktop::Never,
        tone,
    };
    match event {
        Event::Attention(note) => {
            let away = |delivery: Delivery| Delivery {
                desktop: Desktop::WhenAway,
                ..delivery
            };
            match &note.kind {
                NotifyKind::AwaitingApproval { .. }
                | NotifyKind::AwaitingChoice { .. }
                | NotifyKind::PlanReady { .. } => away(card(Urgency::Sticky, Severity::Warning)),
                // A finished turn is state: the sidebar and Activity show it.
                NotifyKind::TurnFinished { .. } => away(Delivery {
                    surface: Surface::Ambient,
                    desktop: Desktop::Never,
                    tone: Severity::Info,
                }),
                NotifyKind::TurnFailed { .. } => away(card(Urgency::Passing, Severity::Error)),
                NotifyKind::Interrupted { effects, .. } => card(
                    Urgency::Passing,
                    if matches!(effects, Effects::None) {
                        Severity::Info
                    } else {
                        Severity::Warning
                    },
                ),
            }
        }
        Event::Client(_) => card(Urgency::Sticky, Severity::Warning),
        Event::Master(..) | Event::Store(..) => card(Urgency::Sticky, Severity::Error),
        Event::Local(local) => match local.operation {
            LocalOperation::OpenLink => card(Urgency::Passing, Severity::Error),
            _ => card(Urgency::Sticky, Severity::Error),
        },
        Event::Request(_) => card(Urgency::Passing, Severity::Error),
        Event::App(trouble) => match trouble {
            AppTrouble::Link(_) | AppTrouble::Task => card(Urgency::Sticky, Severity::Error),
            AppTrouble::State(_) | AppTrouble::Renderer(_) | AppTrouble::Stalled(_) => {
                card(Urgency::Passing, Severity::Warning)
            }
        },
        Event::Hint(_) | Event::Refused(..) => card(Urgency::Passing, Severity::Warning),
        Event::Undo(_) | Event::ChoiceEnded(..) => card(Urgency::Passing, Severity::Info),
    }
}

/// The place `event` belongs to; a card is dropped once the user sees it.
pub(crate) fn place(event: &Event) -> Option<Place> {
    match event {
        Event::Attention(note) => Some(Place::Conversation(note.session)),
        // The open Masters dialog shows a credential failure inline.
        Event::Master(_, MasterTrouble::Credential) => Some(Place::Masters),
        _ => None,
    }
}

/// How long a card for `event` lives.
pub(crate) fn lifetime(event: &Event, delivery: Delivery, now: Instant) -> Lifetime {
    match (event, delivery.surface) {
        (Event::Undo(offer), _) => Lifetime::Until(offer.expires),
        (Event::Attention(note), Surface::Toast(Urgency::Sticky))
            if matches!(
                note.kind,
                NotifyKind::AwaitingApproval { .. }
                    | NotifyKind::AwaitingChoice { .. }
                    | NotifyKind::PlanReady { .. }
            ) =>
        {
            Lifetime::UntilResolved
        }
        (_, Surface::Toast(Urgency::Sticky)) => Lifetime::UntilDismissed,
        (_, _) if delivery.tone == Severity::Info => Lifetime::Until(now + PASSING_INFO),
        _ => Lifetime::Until(now + PASSING_TROUBLE),
    }
}

/// Whether a desktop alert is wanted: enabled and the window away.
pub(crate) fn wants_desktop(delivery: Delivery, policy: DesktopPolicy, viewer: &Viewer) -> bool {
    policy == DesktopPolicy::WhenAway
        && delivery.desktop == Desktop::WhenAway
        && viewer.window() == Window::Away
}
