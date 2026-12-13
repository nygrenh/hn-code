//! The device store: outbox entries, cache writes, warm start and revocation.
use crate::prelude::*;

use std::sync::Arc;

use id_base::{IdempotencyKey, SessionId};
use protocol::{WireBytes, WireEvent, WireEventHash};

use super::{Ctx, MasterState};
use crate::catalog::{CatalogDelta, CatalogProjection};
use crate::config::{CacheMode, OutboxDurability};
use crate::outbox::{Journal, Stored, decode_payload, encode_payload};
use crate::ports::{CacheWrite, CachedMaster, CachedRecord, CursorScope, StoredIntent};
use crate::session::SessionModel;
use crate::store::{ClaimedIntent, StoreWrite};
use crate::view::{ClientEvent, IntentFailure, IntentStatus, Mutation, OutboxState, SyncState};

impl MasterState {
    /// The stored form of a new entry; `None` keeps it in memory only.
    pub(super) fn stored_form(
        ctx: &mut Ctx<'_>,
        mutation: &Mutation,
        key: IdempotencyKey,
    ) -> Option<Stored> {
        if ctx.config.outbox != OutboxDurability::Durable {
            return None;
        }
        let payload = encode_payload(mutation, key)?;
        let created_at = ctx.clock.now().ok()?;
        Some(Stored {
            created_at,
            payload,
        })
    }

    /// Turns outbox changes since the last input into store writes.
    pub(crate) fn flush_outbox(&mut self, ctx: &mut Ctx<'_>) {
        let journal = self.outbox.take_journal();
        if ctx.config.outbox != OutboxDurability::Durable {
            return;
        }
        let mut written = std::collections::BTreeSet::new();
        for change in journal {
            match change {
                Journal::Put(intent) => {
                    // One write carries the entry's latest state.
                    if !written.insert(intent) {
                        continue;
                    }
                    let Some(entry) = self.outbox.get(intent) else {
                        continue;
                    };
                    let Some(stored) = &entry.stored else {
                        continue;
                    };
                    let write = StoreWrite::PutIntent {
                        intent,
                        stored: StoredIntent {
                            master: self.id,
                            idempotency_key: entry.key,
                            session: entry.mutation.session(),
                            state: entry.state(),
                            attempts: entry.attempts(),
                            created_at: stored.created_at,
                            payload: stored.payload.clone(),
                        },
                    };
                    ctx.persist(write);
                }
                Journal::Removed(key) => ctx.persist(StoreWrite::RemoveIntent {
                    master: self.id,
                    key,
                }),
            }
        }
    }

    /// Queues stored entries this runtime now owns; ones already held or
    /// finished in this run are skipped, unreadable ones are deleted.
    pub(crate) fn on_intents_claimed(&mut self, ctx: &mut Ctx<'_>, claimed: Vec<ClaimedIntent>) {
        let wall_now = ctx.clock.now().ok();
        for ClaimedIntent { intent, stored } in claimed {
            let key = stored.idempotency_key;
            if stored.master != self.id || self.outbox.holds_key(key) {
                continue;
            }
            let remove = StoreWrite::RemoveIntent {
                master: self.id,
                key,
            };
            if self.outbox.finished_key(key) {
                ctx.persist(remove);
                continue;
            }
            let decoded = decode_payload(self.id, key, &stored.payload);
            if self.phase.is_terminal() {
                if let Ok(ref mutation) = decoded {
                    Arc::make_mut(ctx.requests).begin_mutation(intent, mutation);
                }
                ctx.persist(remove);
                ctx.intent(
                    intent,
                    IntentStatus::Failed(IntentFailure::MasterUnavailable),
                );
                continue;
            }
            let mutation = match decoded {
                Ok(mutation) => mutation,
                Err(_unreadable) => {
                    ctx.persist(remove);
                    ctx.intent(
                        intent,
                        IntentStatus::Failed(IntentFailure::InvalidRequest {
                            field: String::from("payload"),
                        }),
                    );
                    continue;
                }
            };
            // Left in the store for a later claim once there is room.
            if self.outbox.is_full() {
                break;
            }
            let age = wall_now
                .map(|now| now.saturating_duration_since(stored.created_at))
                .unwrap_or_default();
            let queued_at = ctx.now.checked_sub(age).unwrap_or(ctx.now);
            let state = match stored.state {
                OutboxState::Sent | OutboxState::Uncertain => OutboxState::Uncertain,
                OutboxState::Pending | OutboxState::Conflict => OutboxState::Pending,
            };
            let session = mutation.session();
            let form = Stored {
                created_at: stored.created_at,
                payload: stored.payload,
            };
            Arc::make_mut(ctx.requests).begin_mutation(intent, &mutation);
            self.outbox.restore(
                intent,
                key,
                mutation,
                queued_at,
                Some(form),
                (state, stored.attempts),
            );
            let status = if state == OutboxState::Uncertain {
                IntentStatus::Uncertain
            } else {
                IntentStatus::Queued
            };
            ctx.intent(intent, status);
            self.outbox_changed(ctx, session);
        }
        self.pump(ctx);
    }

    /// Seeds the catalog and keeps cached sessions for offline reading; each
    /// subscription then resumes from the cached cursors.
    pub(crate) fn on_cache_loaded(&mut self, ctx: &mut Ctx<'_>, cached: CachedMaster) {
        if self.phase.is_terminal() {
            return;
        }
        let CachedMaster {
            cursors,
            catalog,
            sessions,
            ..
        } = cached;
        let cursor = cursors
            .iter()
            .find(|cursor| cursor.scope == CursorScope::Sessions)
            .map(|cursor| cursor.cursor);
        if self.catalog.load_cached(self.id, cursor, &catalog) {
            ctx.emit(ClientEvent::SessionListChanged { master: self.id });
        }
        let count = sessions.len();
        self.cached_sessions = sessions.into_iter().collect();
        ctx.emit(ClientEvent::CacheLoaded {
            master: self.id,
            sessions: count,
        });
    }

    /// A new model for `session`, projected from its cached records when the
    /// cache holds a chain that verifies.
    pub(super) fn new_session_model(
        &mut self,
        ctx: &mut Ctx<'_>,
        session: SessionId,
    ) -> SessionModel {
        let mut model = SessionModel::new(self.id, session);
        let Some(records) = self.cached_sessions.remove(&session) else {
            return model;
        };
        let events = records
            .into_iter()
            .map(|record| WireEvent {
                seq: record.seq,
                hash: WireEventHash::from_bytes(record.hash.into_bytes()),
                record: WireBytes::new(record.bytes),
            })
            .collect();
        let mut changes = Vec::new();
        if model.apply_events(events, &mut changes).is_err() {
            self.drop_cached_session(ctx, session);
            return SessionModel::new(self.id, session);
        }
        model.set_sync(SyncState::Cached);
        model
    }

    /// Writes newly verified records of an opened session.
    pub(super) fn cache_records(
        &self,
        ctx: &mut Ctx<'_>,
        session: SessionId,
        records: Vec<CachedRecord>,
    ) {
        if ctx.config.cache == CacheMode::On && !records.is_empty() {
            ctx.persist(StoreWrite::Cache(CacheWrite::Records {
                master: self.id,
                session,
                records,
            }));
        }
    }

    /// Forgets a cached session that failed verification or diverged.
    pub(super) fn drop_cached_session(&mut self, ctx: &mut Ctx<'_>, session: SessionId) {
        self.cached_sessions.remove(&session);
        if ctx.config.cache == CacheMode::On {
            ctx.persist(StoreWrite::Cache(CacheWrite::DropSession {
                master: self.id,
                session,
            }));
        }
    }

    /// Writes what a session-list frame changed.
    pub(super) fn cache_catalog(&self, ctx: &mut Ctx<'_>, delta: CatalogDelta) {
        if ctx.config.cache != CacheMode::On {
            return;
        }
        for key in delta.removed {
            ctx.persist(StoreWrite::Cache(CacheWrite::CatalogRemoved {
                master: self.id,
                key,
            }));
        }
        for row in delta.rows {
            ctx.persist(StoreWrite::Cache(CacheWrite::Catalog {
                master: self.id,
                row,
            }));
        }
        if let Some(cursor) = delta.cursor {
            ctx.persist(StoreWrite::Cache(CacheWrite::Cursor {
                master: self.id,
                scope: CursorScope::Sessions,
                cursor,
            }));
        }
    }

    /// The master revoked this device: the store purges it, and so does memory.
    pub(super) fn purge(&mut self, ctx: &mut Ctx<'_>) {
        ctx.persist(StoreWrite::MasterRevoked { master: self.id });
        self.cached_sessions.clear();
        self.catalog = CatalogProjection::default();
        self.attention = crate::attention::AttentionProjection::default();
        let opened: Vec<SessionId> = self.sessions.keys().copied().collect();
        self.sessions.clear();
        self.queues.clear();
        for session in opened {
            ctx.emit(ClientEvent::SessionGone {
                session: Q::new(self.id, session),
            });
        }
        ctx.emit(ClientEvent::SessionListChanged { master: self.id });
    }
}

/// The records a frame carried, as the cache stores them; taken before
/// verification, so callers keep only the verified prefix.
pub(super) fn cached_records(events: &[WireEvent]) -> Vec<CachedRecord> {
    events
        .iter()
        .map(|event| CachedRecord {
            seq: event.seq,
            hash: event_records::EventHash::from_bytes(event.hash.into_bytes()),
            bytes: event.record.as_slice().to_vec(),
        })
        .collect()
}
