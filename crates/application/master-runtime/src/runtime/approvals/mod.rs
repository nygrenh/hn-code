//! Approvals (S3-1 §2.9) and read-only session reads: `ListApprovals`, `GetSession`
//! detail and the `ReadBlob` reference check.
use crate::prelude::*;

use std::sync::Arc;

use catalog::{ArchivedFilter, PageLimit, SessionAvailability, SessionFilter};
use id_base::{ApprovalId, SessionId};
use integrity_base::BlobDigest;
use session::{
    AllowRuleRecord, ApprovalRecord, OpenMode, SessionDb, SessionSnapshot, re_exports::ChainHead,
};
use session_runtime::{ApprovalResponded, RespondApprovalRequest};
use work_queue::ApprovalTimeout;

use super::MasterRuntime;
use crate::{AttentionKind, data_dir::session_db, error::session_call};

/// Most recently active sessions a cross-session `Recent` listing reads.
pub(crate) const RECENT_SCAN_SESSIONS: usize = 256;

/// Which approvals a listing returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalListing {
    /// Pending only.
    Pending,
    /// Pending and resolved, newest first.
    Recent,
}

/// One listed approval and its session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListedApproval {
    /// The session.
    pub session_id: SessionId,
    /// The approval row.
    pub approval: ApprovalRecord,
}

/// What `GetSession` adds to the index row, read from the session database.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionReadout {
    /// The committed head.
    pub head: ChainHead,
    /// The active branch leaf.
    pub active_leaf: Option<id_base::TurnId>,
    /// Live allow-rules, in the order they were added.
    pub allow_rules: Vec<AllowRuleRecord>,
    /// The approval timeout; `None` waits indefinitely.
    pub approval_timeout: Option<ApprovalTimeout>,
}

impl MasterRuntime {
    /// Answers a pending approval; the first writer wins (S3-1 §2.9).
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown session, `SessionUnavailable`, `Busy`, and the actor's
    /// `Session` kinds: `NotFound{Approval}`, `ApprovalResolved{outcome, by}` when it was
    /// already resolved (nothing changes), `IdempotencyConflict`, `Busy`.
    ///
    /// # Cancellation
    ///
    /// Once routed, the answer is durable even if the caller stops waiting.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn respond_approval(
        &self,
        session_id: SessionId,
        request: RespondApprovalRequest,
    ) -> Result<ApprovalResponded, Error> {
        self.available(session_id).await?;
        let actor = self.supervisor.activate(session_id).await?;
        actor
            .handle
            .respond_approval(request)
            .await
            .map_err(|source| Error::session(source, "approval not answered"))
    }

    /// Reads one approval through the session's actor.
    ///
    /// # Errors
    ///
    /// As [`Self::respond_approval`]; an unknown approval is `None`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn approval(
        &self,
        session_id: SessionId,
        approval: ApprovalId,
    ) -> Result<Option<ApprovalRecord>, Error> {
        self.available(session_id).await?;
        let actor = self.supervisor.activate(session_id).await?;
        actor
            .handle
            .approval(approval)
            .await
            .map_err(|source| Error::session(source, "approval not read"))
    }

    /// Lists approvals, newest request first: one session's, or with `session: None`
    /// pending ones of every session whose attention is a pending approval, or for
    /// `Recent` those of a bounded number of the most recently active sessions,
    /// archived ones included.
    ///
    /// # Errors
    ///
    /// `Catalog`, `SessionUnavailable`, `SessionStore` and `Timeout` for the reads.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_approvals(
        &self,
        session: Option<SessionId>,
        listing: ApprovalListing,
        limit: usize,
    ) -> Result<Vec<ListedApproval>, Error> {
        let mut listed = Vec::new();
        match session {
            Some(session_id) => {
                let snapshot = self.read_snapshot(session_id).await?;
                listed.extend(select(session_id, snapshot.approvals, listing));
            }
            None if listing == ApprovalListing::Recent => {
                self.recent_approvals(&mut listed).await?;
            }
            None => {
                let page = PageLimit::try_from(PageLimit::MAX)
                    .map_err(|source| Error::catalog(source, "page limit rejected"))?;
                let mut after = None;
                loop {
                    let attention = self.list_attention(after, page).await?;
                    for item in attention.items {
                        if let AttentionKind::AwaitingApproval { approval_id, .. } = item.kind {
                            match self.approval(item.session_id, approval_id).await {
                                Ok(Some(approval)) => {
                                    listed.extend(select(item.session_id, vec![approval], listing))
                                }
                                Ok(None) => {}
                                // A session that went away since the listing is skipped.
                                Err(error) if is_gone(&error) => {}
                                Err(error) => return Err(error),
                            }
                        }
                    }
                    match attention.next {
                        Some(next) if listed.len() < limit => after = Some(next),
                        _ => break,
                    }
                }
            }
        }
        listed.sort_by_key(|listed| std::cmp::Reverse(listed.approval.requested_at));
        listed.truncate(limit);
        Ok(listed)
    }

    /// Collects every approval of the most recently active sessions; sessions that went
    /// away or whose files are unusable are skipped.
    async fn recent_approvals(&self, listed: &mut Vec<ListedApproval>) -> Result<(), Error> {
        let filter = SessionFilter {
            project: None,
            archived: ArchivedFilter::Include,
        };
        let wanted = u16::try_from(RECENT_SCAN_SESSIONS).unwrap_or(PageLimit::MAX);
        let page = PageLimit::try_from(wanted.min(PageLimit::MAX))
            .map_err(|source| Error::catalog(source, "page limit rejected"))?;
        let mut after = None;
        let mut scanned = 0;
        loop {
            let sessions = self.list_sessions(filter, after, page).await?;
            for entry in sessions.items {
                scanned += 1;
                let session_id = entry.parts().session_id;
                if entry.parts().availability != SessionAvailability::Ok {
                    continue;
                }
                match self.read_snapshot(session_id).await {
                    Ok(snapshot) => listed.extend(select(
                        session_id,
                        snapshot.approvals,
                        ApprovalListing::Recent,
                    )),
                    Err(error) if is_gone(&error) => {}
                    Err(error) => return Err(error),
                }
                if scanned >= RECENT_SCAN_SESSIONS {
                    return Ok(());
                }
            }
            match sessions.next {
                Some(next) => after = Some(next),
                None => return Ok(()),
            }
        }
    }

    /// Reads the head and policy of a session from its database.
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown session, `SessionUnavailable` for unusable files,
    /// `SessionStore` and `Timeout` for the read.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn session_readout(&self, session_id: SessionId) -> Result<SessionReadout, Error> {
        let snapshot = self.read_snapshot(session_id).await?;
        let summary = snapshot.summary;
        Ok(SessionReadout {
            head: summary.head,
            active_leaf: summary.active_leaf,
            allow_rules: snapshot
                .rules
                .into_iter()
                .filter(|rule| rule.removed_seq.is_none())
                .collect(),
            approval_timeout: summary.approval_timeout,
        })
    }

    /// Whether the session's database references blob `digest`, the `ReadBlob` check.
    ///
    /// # Errors
    ///
    /// As [`Self::session_readout`].
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn blob_referenced(
        &self,
        session_id: SessionId,
        digest: BlobDigest,
    ) -> Result<bool, Error> {
        let deadline = self.shared.deadline();
        self.read_with(session_id, |db| async move {
            session_call(
                deadline,
                db.blob_authorised(digest),
                "blob reference not read",
            )
            .await
        })
        .await
    }

    async fn available(&self, session_id: SessionId) -> Result<(), Error> {
        let entry = self.get_session(session_id).await?;
        match entry.parts().availability {
            SessionAvailability::Ok => Ok(()),
            SessionAvailability::Unavailable(_) | SessionAvailability::Missing(_) => {
                Err(Error::unavailable("session files are not available"))
            }
        }
    }

    /// The shared read-only handle of the session.
    async fn read_only(&self, session_id: SessionId) -> Result<Arc<dyn SessionDb>, Error> {
        self.available(session_id).await?;
        let path = session_db(&self.shared.dir.session_dir(session_id));
        let store = &self.shared.ports.session_store;
        let open = async {
            session_call(
                self.shared.deadline(),
                store.open(&path, OpenMode::ReadOnly),
                "session not opened",
            )
            .await
        };
        self.shared.readers.get(session_id, open).await
    }

    /// Runs `read` on the shared handle; a failed read drops the handle so the next
    /// call reopens.
    async fn read_with<T, F, Fut>(&self, session_id: SessionId, read: F) -> Result<T, Error>
    where
        F: FnOnce(Arc<dyn SessionDb>) -> Fut,
        Fut: std::future::Future<Output = Result<T, Error>>,
    {
        let db = self.read_only(session_id).await?;
        let result = read(db).await;
        if result.is_err() {
            self.shared.readers.evict(session_id).await;
        }
        result
    }

    async fn read_snapshot(&self, session_id: SessionId) -> Result<SessionSnapshot, Error> {
        let deadline = self.shared.deadline();
        self.read_with(session_id, |db| async move {
            session_call(deadline, db.load(), "session not read").await
        })
        .await
    }
}

fn select(
    session_id: SessionId,
    approvals: Vec<ApprovalRecord>,
    listing: ApprovalListing,
) -> impl Iterator<Item = ListedApproval> {
    approvals
        .into_iter()
        .filter(move |approval| listing == ApprovalListing::Recent || approval.resolution.is_none())
        .map(move |approval| ListedApproval {
            session_id,
            approval,
        })
}

fn is_gone(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::SessionUnavailable
            | ErrorKind::Catalog {
                kind: catalog::ErrorKind::NotFound { .. }
            }
    )
}
