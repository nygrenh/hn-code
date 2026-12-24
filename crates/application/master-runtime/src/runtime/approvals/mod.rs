//! Approvals (S3-1 §2.9) and read-only session reads: `ListApprovals`, `GetSession`
//! detail and the `ReadBlob` reference check.
use crate::prelude::*;

use std::sync::Arc;

use catalog::{ArchivedFilter, PageLimit, SessionAvailability, SessionFilter};
use id_base::{ApprovalId, SessionId, ToolCallId, TurnId};
use integrity_base::BlobDigest;
use session::{
    AllowRuleRecord, ApprovalListFilter, ApprovalRecord, ChildCursor, ChildPage, OpenChildren,
    OpenMode, ScriptCursor, ScriptPage, SessionDb, SessionSnapshot, ToolCallRecord,
    re_exports::{ArgsContent, BlobRef, ChainHead},
};
use session_runtime::{ApprovalResponded, ContextUsageView, RespondApprovalRequest};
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

/// Verified bytes of a committed argument range.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArgsRead {
    pub digest: BlobDigest,
    pub offset: u64,
    pub total_size: u64,
    pub data: Vec<u8>,
}

/// Where committed arguments are, and what they must add up to.
struct CommittedArgs {
    text: ArgsText,
    digest: BlobDigest,
    size: u64,
}

enum ArgsText {
    Inline(String),
    Blob(BlobRef),
}

fn check_range(offset: u64, len: u32) -> Result<(), Error> {
    if len == 0 || len > 48 * 1024 || offset.checked_add(u64::from(len)).is_none() {
        return Err(master_runtime_err!(
            Invalid { field: "range" },
            "argument range is invalid"
        ));
    }
    Ok(())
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
    /// How full the model's window is with the next request; `None` without a usable
    /// profile, or when it could not be measured in time.
    pub context: Option<ContextUsageView>,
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

    /// Lists at most `limit` approvals, newest request first: one session's, or with
    /// `session: None` pending ones of every session whose attention is a pending approval, or for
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
                listed = self.approval_page(session_id, listing, None, limit).await?;
            }
            None if listing == ApprovalListing::Recent => {
                self.recent_approvals(&mut listed, limit).await?;
            }
            None => {
                let page = PageLimit::try_from(PageLimit::MAX)
                    .map_err(|source| Error::catalog(source, "page limit rejected"))?;
                let mut after = None;
                loop {
                    let attention = self.list_attention(after, page).await?;
                    for item in attention.items {
                        if !matches!(item.kind, AttentionKind::AwaitingApproval { .. }) {
                            continue;
                        }
                        match self
                            .approval_page(item.session_id, listing, None, limit)
                            .await
                        {
                            Ok(rows) => keep_newest(&mut listed, rows, limit),
                            // A session that went away since the listing is skipped.
                            Err(error) if is_gone(&error) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    match attention.next {
                        Some(next) => after = Some(next),
                        None => break,
                    }
                }
            }
        }
        Ok(listed)
    }

    /// Collects the newest approvals of the most recently active sessions; sessions that went
    /// away or whose files are unusable are skipped.
    async fn recent_approvals(
        &self,
        listed: &mut Vec<ListedApproval>,
        limit: usize,
    ) -> Result<(), Error> {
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
                match self
                    .approval_page(session_id, ApprovalListing::Recent, None, limit)
                    .await
                {
                    Ok(rows) => keep_newest(listed, rows, limit),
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

    /// Reads a bounded page of approval rows in one session, newest first.
    /// A cursor excludes its own request sequence. Read-only and deadline-bound.
    /// # Errors
    /// Invalid limit/cursor, unavailable session, storage errors, or timeout.
    /// # Panics
    /// Never.
    pub async fn approval_page(
        &self,
        session_id: SessionId,
        listing: ApprovalListing,
        before: Option<session::re_exports::EventSeq>,
        limit: usize,
    ) -> Result<Vec<ListedApproval>, Error> {
        let limit = u32::try_from(limit).map_err(|error| {
            master_runtime_err!(
                Invalid { field: "limit" },
                "approval page limit is invalid",
                error
            )
        })?;
        let filter = match listing {
            ApprovalListing::Pending => ApprovalListFilter::Pending,
            ApprovalListing::Recent => ApprovalListFilter::Recent,
        };
        let deadline = self.shared.deadline();
        let rows = self
            .read_with(session_id, |db| async move {
                session_call(
                    deadline,
                    db.list_approvals(filter, before, limit),
                    "approvals not read",
                )
                .await
            })
            .await?;
        Ok(rows
            .into_iter()
            .map(|approval| ListedApproval {
                session_id,
                approval,
            })
            .collect())
    }

    /// Reads durable child rows under the caller's encoded-byte budget.
    /// Read-only, with cursor ownership and deadline enforced by the store.
    /// # Errors
    /// Invalid cursor or limit, unavailable session, storage errors, or timeout.
    /// # Panics
    /// Never.
    pub async fn read_children(
        &self,
        session_id: SessionId,
        parent: ToolCallId,
        cursor: Option<ChildCursor>,
        byte_limit: u32,
    ) -> Result<ChildPage, Error> {
        let deadline = self.shared.deadline();
        self.read_with(session_id, |db| async move {
            session_call(
                deadline,
                db.read_children(parent, cursor, byte_limit),
                "script children not read",
            )
            .await
        })
        .await
    }

    /// Reads model-origin script parents on one turn using a fixed high-water cursor.
    /// Read-only and deadline-bound.
    /// # Errors
    /// Invalid cursor or limit, unavailable session, storage errors, or timeout.
    /// # Panics
    /// Never.
    pub async fn read_scripts(
        &self,
        session_id: SessionId,
        turn: TurnId,
        cursor: Option<ScriptCursor>,
        byte_limit: u32,
    ) -> Result<ScriptPage, Error> {
        let deadline = self.shared.deadline();
        self.read_with(session_id, |db| async move {
            session_call(
                deadline,
                db.read_scripts(turn, cursor, byte_limit),
                "scripts not read",
            )
            .await
        })
        .await
    }

    /// Reads a committed approval argument range after verifying the entire exact argument value.
    /// Read-only. The full verification has one store-operation deadline.
    /// # Errors
    /// Invalid range, missing approval, storage corruption, unavailable session, or timeout.
    /// # Panics
    /// Never.
    pub async fn read_approval_args(
        &self,
        session_id: SessionId,
        id: ApprovalId,
        offset: u64,
        len: u32,
    ) -> Result<ArgsRead, Error> {
        check_range(offset, len)?;
        let deadline = self.shared.deadline();
        let approval = self
            .read_with(session_id, |db| async move {
                session_call(deadline, db.approval(id), "approval not read").await
            })
            .await?
            .ok_or_else(|| {
                master_runtime_err!(
                    SessionStore {
                        kind: session::ErrorKind::NotFound {
                            entity: session::SessionEntity::Approval
                        }
                    },
                    "approval not found"
                )
            })?;
        let args = CommittedArgs {
            text: match approval.args {
                Some(blob) => ArgsText::Blob(blob),
                None => ArgsText::Inline(approval.args_preview.as_str().to_owned()),
            },
            digest: approval.args_digest,
            size: approval.args_size,
        };
        self.args_range(session_id, args, offset, len).await
    }

    /// Reads a range of a tool call's committed arguments, as [`Self::read_approval_args`].
    /// Read-only and deadline-bound.
    /// # Errors
    /// Invalid range, missing call, storage corruption, unavailable session, or timeout.
    /// # Panics
    /// Never.
    pub async fn read_call_args(
        &self,
        session_id: SessionId,
        call: ToolCallId,
        offset: u64,
        len: u32,
    ) -> Result<ArgsRead, Error> {
        check_range(offset, len)?;
        let row = self.tool_row(session_id, call).await?.ok_or_else(|| {
            master_runtime_err!(
                SessionStore {
                    kind: session::ErrorKind::NotFound {
                        entity: session::SessionEntity::ToolCall
                    }
                },
                "tool call not found"
            )
        })?;
        let args = CommittedArgs {
            text: match row.args {
                ArgsContent::Inline(text) => ArgsText::Inline(text.as_str().to_owned()),
                ArgsContent::Blob { blob, .. } => ArgsText::Blob(blob),
            },
            digest: row.args_digest,
            size: row.args_size,
        };
        self.args_range(session_id, args, offset, len).await
    }

    async fn tool_row(
        &self,
        session_id: SessionId,
        call: ToolCallId,
    ) -> Result<Option<ToolCallRecord>, Error> {
        let deadline = self.shared.deadline();
        self.read_with(session_id, |db| async move {
            session_call(deadline, db.tool_call(call), "tool call not read").await
        })
        .await
    }

    /// The executing script and its open children; `None` while no script executes.
    ///
    /// The children's head tags the answer. Read-only and deadline-bound.
    /// # Errors
    /// Invalid limit, unavailable session, a full actor inbox, storage errors, or timeout.
    /// # Panics
    /// Never.
    pub async fn read_open_script(
        &self,
        session_id: SessionId,
        byte_limit: u32,
    ) -> Result<Option<(ToolCallRecord, OpenChildren)>, Error> {
        self.available(session_id).await?;
        let Some(handle) = self.supervisor.peek(session_id).await? else {
            return Ok(None);
        };
        let deadline = self.shared.deadline();
        let open = tokio::time::timeout(deadline, handle.open_script())
            .await
            .map_err(|_elapsed| Error::timeout())?
            .map_err(|source| Error::session(source, "running script not read"))?;
        let Some(parent) = open else {
            return Ok(None);
        };
        let children = self
            .read_with(session_id, |db| async move {
                session_call(
                    deadline,
                    db.read_open_children(parent, byte_limit),
                    "open children not read",
                )
                .await
            })
            .await?;
        // Read last, so a script that ended meanwhile is not reported as running.
        let row = self.tool_row(session_id, parent).await?;
        Ok(row
            .filter(|row| row.completed_seq.is_none())
            .map(|row| (row, children)))
    }

    /// Verifies the whole of `args`, then returns the range.
    async fn args_range(
        &self,
        session_id: SessionId,
        args: CommittedArgs,
        offset: u64,
        len: u32,
    ) -> Result<ArgsRead, Error> {
        const CHUNK: usize = 32 * 1024;
        let deadline = self.shared.deadline();
        if args.size > agent::MAX_TOOL_ARGS_BYTES as u64 {
            return Err(master_runtime_err!(
                Internal,
                "committed argument size is out of range"
            ));
        }
        if offset > args.size {
            return Err(master_runtime_err!(
                Invalid { field: "range" },
                "argument range is invalid"
            ));
        }
        let end = offset.saturating_add(u64::from(len)).min(args.size);
        let corrupt = || master_runtime_err!(Internal, "committed argument integrity failed");
        let data = match &args.text {
            ArgsText::Blob(blob) => {
                let blobs = self
                    .shared
                    .ports
                    .blobs
                    .open(&self.shared.dir.session_dir(session_id))?;
                tokio::time::timeout(deadline, async {
                    let mut hasher = BlobDigest::hasher();
                    let mut position = 0;
                    let mut data = Vec::with_capacity((end - offset) as usize);
                    while position < blob.size {
                        let count = (blob.size - position).min(CHUNK as u64) as usize;
                        let bytes = blobs
                            .read_range(blob, position, count)
                            .await
                            .map_err(|error| Error::session(error, "arguments not read"))?
                            .ok_or_else(corrupt)?;
                        if bytes.len() != count {
                            return Err(corrupt());
                        }
                        hasher.update(&bytes);
                        let next = position + count as u64;
                        let left = offset.max(position);
                        let right = end.min(next);
                        if left < right {
                            data.extend_from_slice(
                                bytes
                                    .get((left - position) as usize..(right - position) as usize)
                                    .ok_or_else(corrupt)?,
                            );
                        }
                        position = next;
                    }
                    if hasher.finalize() != args.digest || blob.size != args.size {
                        return Err(corrupt());
                    }
                    Ok(data)
                })
                .await
                .map_err(|_elapsed| Error::timeout())??
            }
            ArgsText::Inline(text) => {
                let bytes = text.as_bytes();
                if BlobDigest::of(bytes) != args.digest || bytes.len() as u64 != args.size {
                    return Err(corrupt());
                }
                bytes
                    .get(offset as usize..end as usize)
                    .ok_or_else(corrupt)?
                    .to_vec()
            }
        };
        Ok(ArgsRead {
            digest: args.digest,
            offset,
            total_size: args.size,
            data,
        })
    }

    /// Reads the head and policy of a session from its database and measures its context.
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
        let context = self.context_of(session_id, &summary).await;
        Ok(SessionReadout {
            head: summary.head,
            active_leaf: summary.active_leaf,
            allow_rules: snapshot
                .rules
                .into_iter()
                .filter(|rule| rule.removed_seq.is_none())
                .collect(),
            approval_timeout: summary.approval_timeout,
            context,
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

    pub(super) async fn available(&self, session_id: SessionId) -> Result<(), Error> {
        let entry = self.get_session(session_id).await?;
        match entry.parts().availability {
            SessionAvailability::Ok => Ok(()),
            SessionAvailability::Unavailable(_) | SessionAvailability::Missing(_) => {
                Err(Error::unavailable("session files are not available"))
            }
        }
    }

    /// The shared read-only handle of the session.
    pub(super) async fn read_only(
        &self,
        session_id: SessionId,
    ) -> Result<Arc<dyn SessionDb>, Error> {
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
    /// call reopens, unless the request itself was at fault.
    async fn read_with<T, F, Fut>(&self, session_id: SessionId, read: F) -> Result<T, Error>
    where
        F: FnOnce(Arc<dyn SessionDb>) -> Fut,
        Fut: std::future::Future<Output = Result<T, Error>>,
    {
        let db = self.read_only(session_id).await?;
        let result = read(db).await;
        if result.as_ref().is_err_and(|error| !is_rejected(error)) {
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

/// Adds one session's rows and keeps the newest `limit`.
fn keep_newest(listed: &mut Vec<ListedApproval>, rows: Vec<ListedApproval>, limit: usize) {
    listed.extend(rows);
    listed.sort_by_key(|listed| {
        std::cmp::Reverse((
            listed.approval.requested_at,
            listed.session_id,
            listed.approval.requested_seq,
        ))
    });
    listed.truncate(limit);
}

/// Whether the store refused the request's own cursor, limit or id.
fn is_rejected(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::SessionStore {
            kind: session::ErrorKind::InvalidValue { .. } | session::ErrorKind::NotFound { .. }
        }
    )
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
