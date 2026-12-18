//! Typed notices retained independently until dismissed.
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::LocalStoreOperation;
use client_state::re_exports::{MasterId, SessionId, Timestamp};
use client_state::view::{ClientEvent, IntentFailure, MutationKind, Q, Target};

use crate::persist::StateWarning;

pub(crate) use display::LocalOperation;
pub(super) use display::view;

mod display;

const MAX_NOTICES: usize = 8;

/// Whether two causes state the same fact; payloads without equality never match.
fn same_cause(a: &Cause, b: &Cause) -> bool {
    match (a, b) {
        (Cause::Local { operation: x, .. }, Cause::Local { operation: y, .. }) => {
            std::mem::discriminant(x) == std::mem::discriminant(y)
        }
        (Cause::Store(x), Cause::Store(y)) => x == y,
        (Cause::CredentialStore, Cause::CredentialStore)
        | (Cause::TaskStopped, Cause::TaskStopped)
        | (Cause::WrongMaster, Cause::WrongMaster)
        | (Cause::NeedQueueConnection, Cause::NeedQueueConnection)
        | (Cause::QueueRequiresApp, Cause::QueueRequiresApp)
        | (Cause::EmptyQueueMessage, Cause::EmptyQueueMessage)
        | (Cause::UndoUnavailable, Cause::UndoUnavailable) => true,
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NoticeId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub(crate) enum Cause {
    Client(Box<ClientEvent>),
    Failed {
        failure: IntentFailure,
        context: Option<MutationKind>,
        target: Option<Target>,
    },
    Local {
        operation: LocalOperation,
        source: Arc<Error>,
    },
    Link(super::LinkDown),
    State(StateWarning),
    Store(LocalStoreOperation),
    CredentialStore,
    TaskStopped,
    WrongMaster,
    NeedQueueConnection,
    QueueRequiresApp,
    EmptyQueueMessage,
    UndoUnavailable,
    RendererFallback(crate::renderer::Backend),
    Stalled(crate::perf::Stall),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Retry {
    OpenSession(Q<SessionId>),
    Queue(Q<SessionId>),
    Offers(MasterId),
}

#[derive(Clone, Debug)]
pub(crate) struct Notice {
    id: NoticeId,
    pub(crate) severity: Severity,
    pub(crate) cause: Cause,
    pub(crate) at: Option<Timestamp>,
    pub(crate) master: Option<MasterId>,
    pub(crate) target: Option<Target>,
    retry: Option<Retry>,
}

#[derive(Debug, Default)]
pub(crate) struct Notices {
    next: u64,
    shown: Vec<Notice>,
}

impl Notices {
    fn push(
        &mut self,
        severity: Severity,
        cause: Cause,
        master: Option<MasterId>,
        retry: Option<Retry>,
    ) {
        // Only the latest stall is kept, so repeats cannot crowd out other notices.
        if matches!(cause, Cause::Stalled(_)) {
            self.shown
                .retain(|notice| !matches!(notice.cause, Cause::Stalled(_)));
        }
        // A repeat replaces its shown twin, so it moves to the newest slot.
        self.shown.retain(|notice| {
            !(notice.master == master && notice.retry == retry && same_cause(&notice.cause, &cause))
        });
        self.next = self.next.saturating_add(1);
        self.shown.push(Notice {
            id: NoticeId(self.next),
            severity,
            target: match &cause {
                Cause::Failed { target, .. } => *target,
                _ => None,
            },
            cause,
            at: Timestamp::now().ok(),
            master,
            retry,
        });
        if self.shown.len() > MAX_NOTICES {
            self.shown.remove(0);
        }
    }

    pub(crate) fn dismiss(&mut self, id: NoticeId) {
        self.shown.retain(|notice| notice.id != id);
    }

    pub(crate) fn retry(&self, id: NoticeId) -> Option<Retry> {
        self.shown.iter().find(|notice| notice.id == id)?.retry
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.shown.len()
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.shown.clear();
    }

    #[cfg(test)]
    pub(crate) fn latest_text(&self) -> Option<String> {
        self.shown
            .last()
            .map(|notice| crate::errors::wording_text(notice.cause.wording(notice.master)))
    }
}

impl super::App {
    pub(crate) fn notice(&mut self, severity: Severity, cause: Cause, master: Option<MasterId>) {
        self.notices.push(severity, cause, master, None);
    }

    pub(crate) fn local_notice(
        &mut self,
        operation: LocalOperation,
        source: impl Into<Arc<Error>>,
        retry: Option<Retry>,
    ) {
        let source = source.into();
        tracing::warn!(%source, ?operation, "desktop action failed");
        let master = match retry {
            Some(Retry::OpenSession(session) | Retry::Queue(session)) => Some(session.master()),
            Some(Retry::Offers(master)) => Some(master),
            None => None,
        };
        self.notices.push(
            Severity::Error,
            Cause::Local { operation, source },
            master,
            retry,
        );
    }

    pub(super) fn retry_notice(&mut self, id: NoticeId) {
        match self.notices.retry(id) {
            Some(Retry::OpenSession(session)) if self.model.row(session).is_some() => {
                self.switch_to(session);
                self.open_active();
            }
            Some(Retry::Queue(session)) if self.model.row(session).is_some() => {
                self.switch_to(session);
                drop(self.queue_update(crate::queue::QueueMsg::Refresh));
            }
            Some(Retry::Offers(master)) => {
                let _ = self.refresh_offers(master);
            }
            Some(Retry::OpenSession(_) | Retry::Queue(_)) | None => return,
        }
        self.notices.dismiss(id);
    }
}
