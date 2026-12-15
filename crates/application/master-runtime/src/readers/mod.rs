//! Shared read-only session handles: bounded in count and idle time, so reads do not
//! open a database pair per call.
use crate::prelude::*;

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use id_base::SessionId;
use session::SessionDb;
use tokio::sync::Mutex;

/// Most sessions with a cached read handle.
pub(crate) const MAX_READERS: usize = 8;
/// A handle unused this long is closed on the next access.
pub(crate) const READER_IDLE: Duration = Duration::from_secs(30);

struct Entry {
    db: Arc<dyn SessionDb>,
    used: Instant,
}

/// One read-only handle per recently read session.
#[derive(Default)]
pub(crate) struct ReadHandles {
    entries: Mutex<HashMap<SessionId, Entry>>,
}

impl ReadHandles {
    /// The cached handle of `session_id`, or the one `open` returns, which is cached.
    /// Idle handles are dropped; at capacity the least recently used goes.
    pub(crate) async fn get<F>(
        &self,
        session_id: SessionId,
        open: F,
    ) -> Result<Arc<dyn SessionDb>, Error>
    where
        F: std::future::Future<Output = Result<Box<dyn SessionDb>, Error>>,
    {
        let mut entries = self.entries.lock().await;
        let now = Instant::now();
        entries.retain(|_, entry| now.duration_since(entry.used) < READER_IDLE);
        if let Some(entry) = entries.get_mut(&session_id) {
            entry.used = now;
            return Ok(Arc::clone(&entry.db));
        }
        let db: Arc<dyn SessionDb> = Arc::from(open.await?);
        if entries.len() >= MAX_READERS
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(id, _)| *id)
        {
            entries.remove(&oldest);
        }
        entries.insert(
            session_id,
            Entry {
                db: Arc::clone(&db),
                used: now,
            },
        );
        Ok(db)
    }

    /// Drops the handle of `session_id`, after a failed read or before its files go.
    pub(crate) async fn evict(&self, session_id: SessionId) {
        self.entries.lock().await.remove(&session_id);
    }
}

#[cfg(test)]
impl ReadHandles {
    pub(crate) async fn is_empty(&self) -> bool {
        self.entries.lock().await.is_empty()
    }
}
