//! What happened: one variant per kind of fact the user may need to hear about.
use crate::prelude::*;

use std::sync::Arc;

use client_present::{NextStep, Wording};
use client_runtime::LocalStoreOperation;
use client_state::re_exports::MasterId;
use client_state::view::{ClientEvent, IntentFailure, MutationKind, Notification, Target};

use crate::app::LinkDown;
use crate::app::undo::UndoToken;
use crate::model::Model;
use crate::perf::Work;
use crate::persist::StateWarning;

pub(crate) use local::{LocalOperation, Retry};

mod local;

/// One reportable fact.
#[derive(Clone, Debug)]
pub(crate) enum Event {
    /// The attention feed wants a session looked at.
    Attention(Notification),
    /// A master or session level trouble the client state reported.
    Client(Box<ClientEvent>),
    /// A master's identity or credential failed.
    Master(MasterId, MasterTrouble),
    /// A local store operation failed.
    Store(Option<MasterId>, LocalStoreOperation),
    /// A local desktop action failed.
    Local(LocalFailure),
    /// A request to a master failed.
    Request(RequestFailure),
    /// The app itself has trouble.
    App(AppTrouble),
    /// An action was refused for a reason the user can fix.
    Hint(Hint),
    /// A reversible change can be taken back.
    Undo(UndoOffer),
}

/// What went wrong with a master.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MasterTrouble {
    /// The master's key is not the one paired.
    Identity,
    /// The connection could not be saved on this computer.
    Credential,
}

/// A failed local action and how to retry it.
#[derive(Clone, Debug)]
pub(crate) struct LocalFailure {
    pub(crate) operation: LocalOperation,
    pub(crate) source: Arc<Error>,
    pub(crate) retry: Option<Retry>,
}

/// A failed request.
#[derive(Clone, Debug)]
pub(crate) struct RequestFailure {
    pub(crate) failure: IntentFailure,
    pub(crate) context: Option<MutationKind>,
    pub(crate) target: Option<Target>,
    pub(crate) master: Option<MasterId>,
}

/// Trouble with the app itself.
#[derive(Clone, Debug)]
pub(crate) enum AppTrouble {
    Link(LinkDown),
    Task,
    State(StateWarning),
    Renderer(crate::renderer::Backend),
    Stalled(crate::perf::Stall),
}

/// An action that cannot run now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hint {
    NeedQueueConnection,
    QueueRequiresApp,
    EmptyQueueMessage,
    UndoUnavailable,
}

/// An undo on offer.
#[derive(Clone, Debug)]
pub(crate) struct UndoOffer {
    pub(crate) token: UndoToken,
    pub(crate) label: String,
    pub(crate) expires: std::time::Instant,
}

impl Event {
    /// A failed local action with no retry.
    pub(crate) fn local(operation: LocalOperation, source: impl Into<Arc<Error>>) -> Self {
        Self::Local(LocalFailure {
            operation,
            source: source.into(),
            retry: None,
        })
    }

    /// A failed local action that `retry` can repeat.
    pub(crate) fn retryable(
        operation: LocalOperation,
        source: impl Into<Arc<Error>>,
        retry: Retry,
    ) -> Self {
        Self::Local(LocalFailure {
            operation,
            source: source.into(),
            retry: Some(retry),
        })
    }

    /// A failed request.
    pub(crate) fn request(
        failure: IntentFailure,
        context: Option<MutationKind>,
        target: Option<Target>,
        master: Option<MasterId>,
    ) -> Self {
        Self::Request(RequestFailure {
            failure,
            context,
            target,
            master,
        })
    }

    /// The master the event concerns.
    pub(crate) fn master(&self) -> Option<MasterId> {
        match self {
            Self::Attention(note) => Some(note.session.master()),
            Self::Client(event) => client_master(event),
            Self::Master(master, _) => Some(*master),
            Self::Store(master, _) => *master,
            Self::Local(local) => local.retry.map(Retry::master),
            Self::Request(request) => request.master,
            Self::App(_) | Self::Hint(_) | Self::Undo(_) => None,
        }
    }

    /// Whether the card names its master and time, as a notice does.
    pub(crate) const fn stamped(&self) -> bool {
        !matches!(self, Self::Attention(_) | Self::Undo(_))
    }

    /// The card text, titled from `model`.
    pub(crate) fn wording(&self, model: &Model) -> Wording {
        match self {
            Self::Attention(note) => plain(describe(note, model)),
            Self::Client(event) => client_present::client_event(event)
                .unwrap_or_else(|| Wording::label("A session update needs attention")),
            Self::Master(_, trouble) => trouble.wording(),
            Self::Store(_, operation) => Wording::label(match operation {
                LocalStoreOperation::SaveCredential | LocalStoreOperation::SaveEntry => {
                    "The connection could not be saved"
                }
                LocalStoreOperation::Load => "Local data could not be read",
                LocalStoreOperation::QueueFull => "Local changes could not be saved yet",
                _ => "Local data could not be saved",
            }),
            Self::Local(local) => Wording::label(local.operation.title())
                .with_detail(local.source.to_string())
                .with_next(NextStep::Retry),
            Self::Request(request) => request.wording(),
            Self::App(trouble) => trouble.wording(),
            Self::Hint(hint) => Wording::label(match hint {
                Hint::NeedQueueConnection => crate::queue::EDIT_UNAVAILABLE,
                Hint::QueueRequiresApp => "Queue changes need a running app",
                Hint::EmptyQueueMessage => "A queued message cannot be empty",
                Hint::UndoUnavailable => "Undo is no longer available",
            }),
            Self::Undo(offer) => plain(offer.label.clone()),
        }
    }
}

/// A headline-only wording.
fn plain(text: String) -> Wording {
    Wording {
        headline: text.into(),
        detail: None,
        next: None,
    }
}

fn client_master(event: &ClientEvent) -> Option<MasterId> {
    match event {
        ClientEvent::OutboxVolatile { master }
        | ClientEvent::UpgradeRequiredByFrame { master, .. }
        | ClientEvent::Protocol { master, .. }
        | ClientEvent::PairingRequired { master } => Some(*master),
        ClientEvent::IntegrityFailed { session, .. }
        | ClientEvent::UpgradeRequired { session, .. }
        | ClientEvent::SessionGone { session } => Some(session.master()),
        _ => None,
    }
}

/// One-line text of `note`, titled from `model`.
pub(crate) fn describe(note: &Notification, model: &Model) -> String {
    let title = model.row(note.session).map_or_else(
        || "Untitled session".to_owned(),
        |row| crate::labels::session_label(model, row, true),
    );
    let title = crate::labels::with_master(model, note.session.master(), title);
    let wording = client_present::notification(note);
    let mut text = format!("{} · {title}", wording.headline);
    if let Some(detail) = wording.detail {
        text.push_str(". ");
        text.push_str(&detail);
    }
    text
}

impl MasterTrouble {
    fn wording(self) -> Wording {
        match self {
            Self::Identity => Wording::label("Master identity does not match")
                .with_detail("Verify the master's connection details before pairing again."),
            Self::Credential => {
                Wording::label("The connection could not be saved on this computer")
                    .with_next(NextStep::Pair)
            }
        }
    }
}

impl RequestFailure {
    fn wording(&self) -> Wording {
        let mut wording = client_present::failure(&self.failure, self.master);
        if let Some(title) = self.context.and_then(crate::errors::failure_title) {
            let detail = crate::errors::wording_text(wording.clone());
            let next = wording.next;
            wording = Wording::label(title).with_detail(detail);
            wording.next = next;
        }
        wording
    }
}

impl AppTrouble {
    fn wording(&self) -> Wording {
        match self {
            Self::Link(reason) => reason.wording(),
            Self::Task => Wording::label("A background task stopped"),
            Self::State(warning) => warning.wording(),
            Self::Renderer(crate::renderer::Backend::Software) => {
                Wording::label("Drawing without the GPU, so the app is slow. The log says why")
            }
            Self::Renderer(_) => Wording::label(
                "Vulkan did not work, drawing with OpenGL. This can be slow; the log says why",
            ),
            Self::Stalled(stall) => Wording {
                headline: format!(
                    "The window stopped responding for {:.1} s",
                    stall.lasted.as_secs_f64()
                )
                .into(),
                detail: Some(
                    format!(
                        "It was busy {}. Details are in the log.",
                        match stall.work {
                            Work::Update => "applying a change",
                            Work::View => "building the window",
                            Work::Layout => "laying out the window",
                            Work::Event => "handling input",
                            Work::Draw => "drawing the window",
                        }
                    )
                    .into(),
                ),
                next: None,
            },
        }
    }
}
