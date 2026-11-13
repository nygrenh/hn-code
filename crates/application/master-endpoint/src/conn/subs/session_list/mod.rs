//! The `SubscribeSessionList` pump: snapshot or changes from the cursor, `Live`, then
//! changes after each catalog commit (S3-2 §3.7, §5.2).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use catalog::{ArchivedFilter, FeedCursor, FeedRead, FeedResume, PageLimit, SessionFilter};
use observe_base::tracing::debug;
use protocol::{
    CatalogChangeEntry, Corr, Kind, MAX_BODY, Page, ProjectInfo, ResetReason, ServerBody,
    SessionListChanges, SessionListSnapshotPage, SessionSummary, SubHead, SubId,
    SubscribeSessionList,
};

use super::{durable, live, opened, release, reset, runtime_refused};
use crate::{
    conn::{Conn, outbound::SubKey},
    wire::outbound,
};

/// Rows read per catalog call.
const READ_LIMIT: u16 = 200;
/// The encoded size one snapshot or change frame aims for.
const FRAME_BUDGET: usize = MAX_BODY / 2;

/// Registers a session-list sub, answers `Subscribed`, then pumps until it ends.
pub(crate) async fn session_list(
    conn: Arc<Conn>,
    corr: Corr,
    sub: SubId,
    body: SubscribeSessionList,
) {
    let runtime = &conn.shared.runtime;
    let Ok(limit) = PageLimit::try_from(READ_LIMIT) else {
        return super::refused(
            &conn,
            corr,
            sub,
            crate::wire::errors::internal("page limit rejected"),
        );
    };
    let mut watch = runtime.feed_watch();
    let position = match runtime.feed_position().await {
        Ok(position) => position,
        Err(error) => {
            return runtime_refused(&conn, corr, sub, &error, Kind::SUBSCRIBE_SESSION_LIST);
        }
    };
    let filter = SessionFilter {
        project: body.project_id,
        archived: match body.include_archived {
            protocol::Archived::Yes => ArchivedFilter::Include,
            protocol::Archived::No => ArchivedFilter::Exclude,
        },
    };
    let resume_from = body
        .from
        .and_then(|from| FeedCursor::try_from(from.seq).ok())
        .filter(|cursor| position.resume(*cursor) == FeedResume::Changes);
    let head = SubHead::Feed {
        head_seq: position.head().to_u64(),
    };
    let sent = resume_from.map_or(0, FeedCursor::to_u64);
    let Some(key) = opened(&conn, corr, sub, sent, head) else {
        return;
    };
    let mut cursor = match resume_from {
        Some(cursor) => cursor,
        None => {
            if !snapshot(&conn, key, filter, position.head(), limit).await {
                return release(&conn, key);
            }
            position.head()
        }
    };
    let mut live_sent = false;
    loop {
        conn.out.room(key).await;
        let read = runtime.session_list_since(cursor, limit).await;
        let page = match read {
            Ok(FeedRead::Changes(page)) => page,
            Ok(FeedRead::SnapshotRequired) => {
                reset(
                    &conn,
                    key,
                    ResetReason::RESYNC_REQUIRED,
                    cursor.to_u64().saturating_add(1),
                );
                break;
            }
            Err(error) => {
                debug!(error = %error, "session feed not read");
                reset(
                    &conn,
                    key,
                    ResetReason::SOURCE_RESTARTED,
                    cursor.to_u64().saturating_add(1),
                );
                break;
            }
        };
        let changes: Vec<CatalogChangeEntry> = page
            .items
            .into_iter()
            .filter_map(|change| filter.apply(change))
            .map(|change| outbound::catalog_change(&change))
            .collect();
        if !changes_frames(&conn, key, changes) {
            break;
        }
        cursor = page.next;
        if page.more {
            continue;
        }
        if !live_sent {
            if !live(&conn, key, cursor.to_u64().saturating_add(1)) {
                break;
            }
            live_sent = true;
        }
        tokio::select! {
            changed = watch.changed() => {
                if changed.is_err() {
                    super::end(&conn, key, protocol::EndReason::SHUTDOWN);
                    break;
                }
            }
            () = conn.out.closed().cancelled() => break,
        }
    }
    release(&conn, key);
}

/// Sends projects and sessions as snapshot pages; the last carries `cursor`.
async fn snapshot(
    conn: &Conn,
    key: SubKey,
    filter: SessionFilter,
    cursor: FeedCursor,
    limit: PageLimit,
) -> bool {
    let runtime = &conn.shared.runtime;
    let all = PageLimit::try_from(PageLimit::MAX).unwrap_or(limit);
    let projects = match runtime.list_projects(filter.archived, all).await {
        Ok(projects) => projects,
        Err(error) => {
            debug!(error = %error, "projects not listed for a snapshot");
            reset(conn, key, ResetReason::SOURCE_RESTARTED, 0);
            return false;
        }
    };
    let mut pages = Pages::new(conn, key, cursor);
    for project in projects.iter().filter(|project| {
        filter
            .project
            .is_none_or(|wanted| wanted == project.project_id)
    }) {
        if !pages.project(outbound::project_info(project)) {
            return false;
        }
    }
    let mut after = None;
    loop {
        conn.out.room(key).await;
        let page = match runtime.list_sessions(filter, after, limit).await {
            Ok(page) => page,
            Err(error) => {
                debug!(error = %error, "sessions not listed for a snapshot");
                reset(conn, key, ResetReason::SOURCE_RESTARTED, 0);
                return false;
            }
        };
        for entry in &page.items {
            if !pages.session(outbound::session_summary(entry)) {
                return false;
            }
        }
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    pages.finish()
}

struct Pages<'a> {
    conn: &'a Conn,
    key: SubKey,
    cursor: FeedCursor,
    projects: Vec<ProjectInfo>,
    sessions: Vec<SessionSummary>,
    size: usize,
}

impl<'a> Pages<'a> {
    fn new(conn: &'a Conn, key: SubKey, cursor: FeedCursor) -> Self {
        Self {
            conn,
            key,
            cursor,
            projects: Vec::new(),
            sessions: Vec::new(),
            size: 0,
        }
    }

    fn project(&mut self, project: ProjectInfo) -> bool {
        let cost = project
            .repo_path
            .len()
            .saturating_mul(2)
            .saturating_add(512);
        if !self.room(cost) {
            return false;
        }
        self.projects.push(project);
        true
    }

    fn session(&mut self, session: SessionSummary) -> bool {
        let cost = session.title.len().saturating_mul(2).saturating_add(512);
        if !self.room(cost) {
            return false;
        }
        self.sessions.push(session);
        true
    }

    fn room(&mut self, cost: usize) -> bool {
        let full = self.size.saturating_add(cost) > FRAME_BUDGET
            || self.projects.len().saturating_add(self.sessions.len())
                >= protocol::MAX_PUSH_ENTRIES;
        if full && !self.send(Page::More) {
            return false;
        }
        self.size = self.size.saturating_add(cost);
        true
    }

    fn send(&mut self, page: Page) -> bool {
        self.size = 0;
        let body = ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page,
            projects: std::mem::take(&mut self.projects),
            sessions: std::mem::take(&mut self.sessions),
            cursor: protocol::FeedCursor {
                seq: self.cursor.to_u64(),
            },
        });
        durable(self.conn, self.key, body, Some(self.cursor.to_u64()))
    }

    fn finish(mut self) -> bool {
        self.send(Page::Last)
    }
}

/// Sends changes in frames of at least one entry each.
fn changes_frames(conn: &Conn, key: SubKey, changes: Vec<CatalogChangeEntry>) -> bool {
    let mut batch = Vec::new();
    let mut size = 0_usize;
    for change in changes {
        let cost = match &change.change {
            protocol::CatalogChange::ProjectUpsert(project) => {
                project.repo_path.len().saturating_mul(2)
            }
            protocol::CatalogChange::SessionUpsert(session) => {
                session.title.len().saturating_mul(2)
            }
            _ => 0,
        }
        .saturating_add(512);
        if !batch.is_empty() && size.saturating_add(cost) > FRAME_BUDGET {
            if !send_changes(conn, key, std::mem::take(&mut batch)) {
                return false;
            }
            size = 0;
        }
        size = size.saturating_add(cost);
        batch.push(change);
    }
    batch.is_empty() || send_changes(conn, key, batch)
}

fn send_changes(conn: &Conn, key: SubKey, changes: Vec<CatalogChangeEntry>) -> bool {
    let through = changes.last().map(|change| change.seq);
    durable(
        conn,
        key,
        ServerBody::SessionListChanges(SessionListChanges { changes }),
        through,
    )
}
