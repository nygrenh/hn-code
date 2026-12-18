//! Local desktop actions that can fail, and how to retry them.
use crate::prelude::*;

use client_state::re_exports::{MasterId, SessionId};
use client_state::view::{MutationKind, Q};

/// The local action that failed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalOperation {
    SaveUi,
    Shutdown,
    CloseCheck,
    Submit,
    OpenSession,
    OpenLink,
    OpenQueue,
    RefreshQueue,
    RefreshOffers,
    QueueChange(Option<MutationKind>),
}

impl LocalOperation {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::SaveUi => "Window preferences could not be saved",
            Self::Shutdown => "The client did not stop cleanly",
            Self::CloseCheck => "The current changes could not be verified",
            Self::Submit => "The request was not sent",
            Self::OpenSession => "The session could not be opened",
            Self::OpenLink => "The link could not be opened",
            Self::OpenQueue => "The queue could not be opened",
            Self::RefreshQueue => "The queue could not be refreshed",
            Self::RefreshOffers => "Model profiles could not be refreshed",
            Self::QueueChange(kind) => kind
                .and_then(crate::errors::failure_title)
                .unwrap_or("The queue change was not sent"),
        }
    }
}

/// What the retry button repeats.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Retry {
    OpenSession(Q<SessionId>),
    Queue(Q<SessionId>),
    Offers(MasterId),
}

impl Retry {
    /// The master the retry talks to.
    pub(crate) fn master(self) -> MasterId {
        match self {
            Self::OpenSession(session) | Self::Queue(session) => session.master(),
            Self::Offers(master) => master,
        }
    }
}
