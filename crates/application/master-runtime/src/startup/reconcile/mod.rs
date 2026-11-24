//! Catalog reconcile against `sessions/*` (S3-3 §8.1 recovery, §8.4 steps 2-5).
use crate::prelude::*;

use std::collections::{HashMap, HashSet};

use catalog::{
    AdoptSession, AvailabilityReason, CreateSessionFinish, IdempotencyCompletion, IdempotencyRef,
    PageLimit, PendingResolution, SessionAvailability, SessionIndexEntry, SessionLifecycle,
    SessionStatus,
};
use id_base::SessionId;
use observe_base::tracing::{info, warn};
use session::{OpenMode, SessionSnapshot};

use super::{Reconciled, now};
use crate::{
    convert,
    create::created_outcome,
    data_dir::{list_create_dirs, list_session_dirs, remove_tree, rename_synced, session_db},
    delete::{self, DeleteContext, Deletions},
    error::session_call,
    resources::Resources,
    shared::Shared,
};

const PAGE: u16 = 256;

/// Resolves interrupted creates, adopts or quarantines orphan directories, marks
/// missing ones, and lists the sessions to activate.
///
/// # Errors
///
/// Catalog and filesystem errors stop startup; reconcile is idempotent, so the next
/// start resumes it.
pub(crate) async fn reconcile(
    shared: &Shared,
    resources: &Resources,
    deletions: &Deletions,
) -> Result<Reconciled, Error> {
    let mut entries = scan(shared).await?;
    let pending = pending_by_session(shared).await?;
    let mut linked = HashSet::new();
    for entry in entries.values() {
        let session_id = entry.parts().session_id;
        match entry.parts().lifecycle {
            SessionLifecycle::Creating => {
                linked.insert(session_id);
                finish_or_abandon(shared, session_id, entry, pending.get(&session_id)).await?;
            }
            // Delete tx2 completes every record linked to the row.
            SessionLifecycle::Deleting(_) => {
                linked.insert(session_id);
            }
            SessionLifecycle::Active | SessionLifecycle::Archived(_) => {}
        }
    }
    let context = DeleteContext {
        shared,
        resources,
        supervisor: None,
        catalog: None,
        deletions,
        #[cfg(test)]
        fault: None,
    };
    for entry in entries.values() {
        let session_id = entry.parts().session_id;
        if matches!(entry.parts().lifecycle, SessionLifecycle::Deleting(_)) {
            match delete::resume(&context, session_id).await {
                Ok(()) => info!(session = %session_id, "interrupted session delete finished"),
                // The row stays hidden and the next start retries it.
                Err(error) => {
                    warn!(session = %session_id, error = %error, "session delete not resumed")
                }
            }
        }
    }
    for (session_id, reference) in &pending {
        if !linked.contains(session_id) {
            shared
                .call(
                    shared
                        .store()
                        .resolve_pending_idempotency(*reference, PendingResolution::Discard),
                    "pending command not resolved",
                )
                .await?;
        }
    }
    let tmp = shared.dir.tmp_dir();
    let leftovers = shared
        .blocking("list-create-dirs", move || list_create_dirs(&tmp))
        .await?;
    for (_, path) in leftovers {
        shared
            .blocking("remove-create-dir", move || remove_tree(&path))
            .await?;
    }
    entries = scan(shared).await?;
    let present = adopt_orphans(shared, &entries).await?;
    let mut reconciled = Reconciled::default();
    for entry in entries.values() {
        let parts = entry.parts();
        if !matches!(
            parts.lifecycle,
            SessionLifecycle::Active | SessionLifecycle::Archived(_)
        ) {
            continue;
        }
        let exists = present.contains(&parts.session_id);
        let availability = if exists {
            SessionAvailability::Ok
        } else {
            SessionAvailability::Missing(reason("session directory is missing")?)
        };
        if parts.availability != availability {
            shared
                .call(
                    shared
                        .store()
                        .set_session_availability(parts.session_id, availability),
                    "availability not recorded",
                )
                .await?;
        }
        if exists
            && parts.lifecycle == SessionLifecycle::Active
            && (parts.open_epoch.is_some() || parts.summary.status != SessionStatus::Idle)
        {
            reconciled.activate.push(parts.session_id);
        }
    }
    Ok(reconciled)
}

async fn scan(shared: &Shared) -> Result<HashMap<SessionId, SessionIndexEntry>, Error> {
    let limit = page_limit()?;
    let mut entries = HashMap::new();
    let mut after = None;
    loop {
        let page = shared
            .call(
                shared.store().scan_sessions(after, limit),
                "session scan failed",
            )
            .await?;
        for entry in page.items {
            entries.insert(entry.parts().session_id, entry);
        }
        match page.next {
            Some(next) => after = Some(next),
            None => return Ok(entries),
        }
    }
}

async fn pending_by_session(shared: &Shared) -> Result<HashMap<SessionId, IdempotencyRef>, Error> {
    let pending = shared
        .call(
            shared.store().list_pending_idempotency(page_limit()?),
            "pending commands not read",
        )
        .await?;
    Ok(pending
        .into_iter()
        .map(|record| (record.session_id, record.claim.reference))
        .collect())
}

/// Finishes a create whose directory was renamed into place; otherwise rolls it back.
async fn finish_or_abandon(
    shared: &Shared,
    session_id: SessionId,
    entry: &SessionIndexEntry,
    pending: Option<&IdempotencyRef>,
) -> Result<(), Error> {
    let dir = shared.dir.session_dir(session_id);
    let snapshot = match pending {
        Some(_) => read_snapshot(shared, session_id, &dir).await,
        None => None,
    };
    if let (Some(snapshot), Some(reference)) = (snapshot, pending)
        && snapshot.meta.master_id == shared.master_id
        && snapshot.meta.project_id == entry.parts().project_id
    {
        let finish = CreateSessionFinish {
            session_id,
            summary: convert::summary(&snapshot.summary)?,
            completion: IdempotencyCompletion {
                reference: *reference,
                outcome: created_outcome(session_id)?,
                completed_at: now()?,
            },
        };
        shared
            .call(
                shared.store().create_session_finish(finish),
                "create not finished",
            )
            .await?;
        info!(session = %session_id, "interrupted session create finished");
        return Ok(());
    }
    let tmp = shared.dir.create_dir(session_id);
    shared
        .blocking("remove-create-dir", move || remove_tree(&tmp))
        .await?;
    shared
        .call(
            shared.store().abandon_session_create(session_id),
            "create not abandoned",
        )
        .await?;
    info!(session = %session_id, "interrupted session create rolled back");
    Ok(())
}

/// Adopts orphan directories that belong here, quarantines the rest, and returns the
/// sessions whose directory exists.
async fn adopt_orphans(
    shared: &Shared,
    entries: &HashMap<SessionId, SessionIndexEntry>,
) -> Result<HashSet<SessionId>, Error> {
    let sessions = shared.dir.sessions_dir();
    let names = shared
        .blocking("list-session-dirs", move || list_session_dirs(&sessions))
        .await?;
    let mut present = HashSet::new();
    for dir_name in names {
        let Some(session_id) = dir_name.session_id else {
            warn!(name = %dir_name.name, "ignoring a non-canonical session directory");
            continue;
        };
        if entries.contains_key(&session_id) {
            present.insert(session_id);
            continue;
        }
        let dir = shared.dir.session_dir(session_id);
        if adopt(shared, session_id, &dir).await? {
            present.insert(session_id);
        } else {
            quarantine(shared, &dir_name.name).await?;
        }
    }
    Ok(present)
}

async fn adopt(
    shared: &Shared,
    session_id: SessionId,
    dir: &std::path::Path,
) -> Result<bool, Error> {
    let Some(snapshot) = read_snapshot(shared, session_id, dir).await else {
        return Ok(false);
    };
    let meta = snapshot.meta;
    if meta.master_id != shared.master_id
        || shared
            .call(
                shared.store().get_project(meta.project_id),
                "project read failed",
            )
            .await
            .is_err()
    {
        return Ok(false);
    }
    let adopt = AdoptSession {
        session_id,
        project_id: meta.project_id,
        summary: convert::summary(&snapshot.summary)?,
        created_by: convert::catalog_actor(meta.created_by),
        created_at: meta.created_at,
    };
    shared
        .call(shared.store().adopt_session(adopt), "session not adopted")
        .await?;
    warn!(session = %session_id, "orphan session adopted; catalog attribution and archive state are lost");
    Ok(true)
}

async fn quarantine(shared: &Shared, name: &str) -> Result<(), Error> {
    let from = shared.dir.sessions_dir().join(name);
    let to = shared
        .dir
        .quarantine_dir()
        .join(format!("{name}.{}", now()?.unix_millis()));
    warn!(name = %name, "quarantining a session directory that cannot be adopted");
    shared
        .blocking("quarantine-session", move || rename_synced(&from, &to))
        .await
}

/// Reads a session database read-only; any failure means it cannot be used here.
async fn read_snapshot(
    shared: &Shared,
    session_id: SessionId,
    dir: &std::path::Path,
) -> Option<SessionSnapshot> {
    let path = session_db(dir);
    let deadline = shared.deadline();
    let read = async {
        let db = session_call(
            deadline,
            shared.ports.session_store.open(&path, OpenMode::ReadOnly),
            "session database not opened",
        )
        .await?;
        session_call(deadline, db.load(), "session database not read").await
    };
    match read.await {
        Ok(snapshot) if snapshot.meta.session_id == session_id => Some(snapshot),
        Ok(_) => None,
        Err(error) => {
            warn!(session = %session_id, error = %error, "session database unreadable");
            None
        }
    }
}

fn page_limit() -> Result<PageLimit, Error> {
    PageLimit::try_from(PAGE).map_err(|source| Error::catalog(source, "invalid page limit"))
}

fn reason(text: &'static str) -> Result<AvailabilityReason, Error> {
    AvailabilityReason::try_from(text).map_err(|source| Error::catalog(source, "invalid reason"))
}
