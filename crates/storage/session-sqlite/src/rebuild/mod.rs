//! Rewrites the projection tables from `events` and `work_items` (S3-3 §8.5 step 5).
use crate::prelude::*;

use event_log::ChainHead;
use event_records::EventRecord;
use session::{
    Lease, SessionKey, SessionState, SessionStatus, SessionSummary, StatusInputs, derive_status,
    error_mark_from_rows, project,
};
use work_queue::{ItemState, QueueConfig, QueueLimits, WorkQueue};

use crate::{
    SqliteSessionDb,
    columns::seq,
    error::{corrupt, not_found},
    lease::check_fence,
    log::event_page,
    meta::select_meta,
    projection::apply_change,
    queue::{read_last_terminal, read_latest_submitted, read_live_items},
    state::{read_summary, write_summary},
};

const ENTITY: SessionEntity = SessionEntity::Projection;

/// What the replay of the log leaves behind.
struct Replayed {
    state: SessionState,
    head: ChainHead,
    last: Timestamp,
}

impl SqliteSessionDb {
    pub(crate) async fn rebuild(&self, lease: &Lease) -> StoreResult<SessionSummary> {
        let mut tx = self.begin_write().await?;
        check_fence(&mut tx, lease, None).await?;
        let meta = select_meta(&mut tx).await?;
        // A broken row is what a rebuild repairs, so it only loses the version history.
        let previous = read_summary(&mut tx, meta.session_id).await.ok();
        reset_tables(&mut tx).await?;
        let replayed = replay(&mut tx, meta.key()).await?;
        let summary = rebuilt_summary(
            &mut tx,
            replayed,
            previous.as_ref(),
            QueueConfig {
                limits: QueueLimits::default(),
            },
        )
        .await?;
        write_summary(&mut tx, &summary).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(summary)
    }
}

/// Empties every projection table. Some refer to each other in a circle, so this needs a
/// transaction with deferred foreign keys.
async fn reset_tables(conn: &mut SqliteConnection) -> StoreResult<()> {
    sqlx::query!("DELETE FROM session_state")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM approvals")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM running_tool_progress")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM context_root_messages")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM plan_decisions")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM tool_calls")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM model_calls")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM blocks")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM message_attachments")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM messages")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM turns")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM context_roots")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM context_summaries")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM summary_choices")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM plans")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM allow_rules")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM workspace_actions")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    Ok(())
}

/// Drives `project` over the log and writes each delta through the commit path.
async fn replay(conn: &mut SqliteConnection, key: SessionKey) -> StoreResult<Replayed> {
    let mut state = SessionState::empty(key).stored(ENTITY, "state")?;
    let mut head = None;
    let mut last = None;
    let mut from = 1;
    loop {
        let page = event_page(conn, from).await?;
        let Some(tail) = page.last() else {
            break;
        };
        from = seq(tail.record().seq())?.saturating_add(1);
        for encoded in &page {
            let record: &EventRecord = encoded.record();
            let delta = project(&state, record).stored(SessionEntity::Event, "projection")?;
            for change in delta.changes() {
                apply_change(conn, change).await?;
            }
            state.apply(&delta);
            head = Some(ChainHead::from_trusted(
                key.session_id,
                record.seq(),
                encoded.hash(),
            ));
            last = Some(record.occurred_at());
        }
    }
    state
        .ensure_settled()
        .stored(SessionEntity::Event, "follow_up")?;
    let (Some(head), Some(last)) = (head, last) else {
        return Err(not_found(SessionEntity::Event));
    };
    Ok(Replayed { state, head, last })
}

/// Derives the summary from the replay and the queue rows; a rebuild is an index change.
async fn rebuilt_summary(
    conn: &mut SqliteConnection,
    replayed: Replayed,
    previous: Option<&SessionSummary>,
    config: QueueConfig,
) -> StoreResult<SessionSummary> {
    let Replayed { state, head, last } = replayed;
    let items = read_live_items(conn).await?;
    let queue = WorkQueue::restore(config, items).stored(SessionEntity::WorkItem, "queue")?;
    let terminal = read_last_terminal(conn).await?;
    let submitted = read_latest_submitted(conn).await?;
    let last_terminal = match &terminal {
        None => None,
        Some(item) => {
            let finished = item
                .finished_at()
                .ok_or_else(|| corrupt(SessionEntity::WorkItem, "finished_at"))?;
            Some((item.kind(), item.state(), finished))
        }
    };
    let mark = error_mark_from_rows(last_terminal, submitted);
    let pending = state
        .running()
        .and_then(|running| running.pending_approval());
    let pending_choice = state.choices().pending().map(|open| open.choice_id);
    let status: SessionStatus = derive_status(StatusInputs::from_queue(
        &queue,
        pending,
        pending_choice,
        mark,
    ));
    let policy = state.policy();
    let queued = queue
        .items()
        .filter(|item| item.state() == &ItemState::Queued)
        .count();
    Ok(SessionSummary {
        head,
        title: state.title().clone(),
        title_origin: state.title_origin(),
        mode: policy.mode(),
        default_profile_id: policy.default_profile(),
        approval_timeout: policy.approval_timeout(),
        active_leaf: state.tree().active_leaf(),
        status,
        last_activity_at: previous.map_or(last, |previous| previous.last_activity_at.max(last)),
        summary_version: previous.map_or(1, |previous| previous.summary_version.saturating_add(1)),
        policy_revision: policy.revision(),
        queued_count: u32::try_from(queued).unwrap_or(u32::MAX),
        pending_approval: pending,
        pending_approval_count: state.running().map_or(0, |running| {
            u32::try_from(running.pending_approvals().count()).unwrap_or(u32::MAX)
        }),
        pending_choice,
    })
}
