//! The client-state port implementations; each call is one transaction.
use crate::prelude::*;

use client_state::{
    CacheWrite, CachedMaster, CachedRecord, ClientCache, ClientRegistry, CursorScope, OutboxStore,
    OwnerInstance, RegistryRecord, StoredIntent,
};
use id_base::{IdempotencyKey, MasterId, SessionId};
use std::future::Future;
use std::pin::Pin;

use sqlx::{Sqlite, Transaction};
use storage_base::SqliteDb;

use crate::columns::now;
use crate::error::{invalid, to_port};
use crate::store::SqliteClientCache;
use crate::{cache, events, outbox, registry};

const REGISTRY: &str = "client registry";
const OUTBOX: &str = "client outbox";
const CACHE: &str = "client cache";

impl ClientRegistry for SqliteClientCache {
    fn masters(&self) -> Result<Vec<RegistryRecord>, client_state::Error> {
        self.call(|worker| {
            worker.block_on(async {
                let mut conn = worker.db().pool().acquire().await.sql()?;
                registry::all(&mut conn).await
            })
        })
        .map_err(to_port(REGISTRY))
    }

    fn upsert_master(&self, record: &RegistryRecord) -> Result<(), client_state::Error> {
        let record = record.clone();
        self.write(move |tx| Box::pin(async move { registry::upsert(tx, &record).await }))
            .map_err(to_port(REGISTRY))
    }

    fn record_ready(&self, master: MasterId, at: Timestamp) -> Result<(), client_state::Error> {
        self.write(move |tx| Box::pin(registry::record_ready(tx, master, at)))
            .map_err(to_port(REGISTRY))
    }

    fn revoke_master(&self, master: MasterId) -> Result<(), client_state::Error> {
        self.write(move |tx| {
            Box::pin(async move {
                registry::mark_revoked(tx, master).await?;
                cache::purge(tx, master).await?;
                outbox::purge(tx, master).await
            })
        })
        .map_err(to_port(REGISTRY))
    }

    fn remove_master(&self, master: MasterId) -> Result<(), client_state::Error> {
        self.write(move |tx| Box::pin(registry::remove(tx, master)))
            .map_err(to_port(REGISTRY))
    }
}

impl OutboxStore for SqliteClientCache {
    fn put_intent(
        &self,
        owner: OwnerInstance,
        intent: &StoredIntent,
        now: Timestamp,
    ) -> Result<(), client_state::Error> {
        let intent = intent.clone();
        self.write(move |tx| Box::pin(async move { outbox::put(tx, owner, &intent, now).await }))
            .map_err(to_port(OUTBOX))
    }

    fn remove_intent(
        &self,
        owner: OwnerInstance,
        master: MasterId,
        key: IdempotencyKey,
    ) -> Result<(), client_state::Error> {
        self.write(move |tx| Box::pin(outbox::remove(tx, owner, master, key)))
            .map_err(to_port(OUTBOX))
    }

    fn heartbeat(&self, owner: OwnerInstance, now: Timestamp) -> Result<(), client_state::Error> {
        self.write(move |tx| Box::pin(outbox::heartbeat(tx, owner, now)))
            .map_err(to_port(OUTBOX))
    }

    fn claim_intents(
        &self,
        owner: OwnerInstance,
        master: MasterId,
        now: Timestamp,
    ) -> Result<Vec<StoredIntent>, client_state::Error> {
        self.write(move |tx| Box::pin(outbox::claim(tx, owner, master, now)))
            .map_err(to_port(OUTBOX))
    }
}

impl ClientCache for SqliteClientCache {
    fn load(&mut self, master: MasterId) -> Result<CachedMaster, client_state::Error> {
        self.load_master(master).map_err(to_port(CACHE))
    }

    fn load_session(
        &mut self,
        master: MasterId,
        session: SessionId,
    ) -> Result<Option<Vec<CachedRecord>>, client_state::Error> {
        self.load_sessions(master, Some(session))
            .map(|(mut sessions, _dropped)| sessions.pop().map(|(_, records)| records))
            .map_err(to_port(CACHE))
    }

    fn apply(&mut self, write: CacheWrite) -> Result<(), client_state::Error> {
        self.apply_write(write).map_err(to_port(CACHE))
    }
}

type Tx = Transaction<'static, Sqlite>;

/// The work of one write transaction.
type TxFuture<'t, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + 't>>;

type Loaded = (Vec<(SessionId, Vec<CachedRecord>)>, Vec<SessionId>);

impl SqliteClientCache {
    /// Runs `work` in one `BEGIN IMMEDIATE` transaction, committed on success.
    fn write<T, F>(&self, work: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: for<'t> FnOnce(&'t mut Tx) -> TxFuture<'t, T> + Send + 'static,
    {
        self.call(move |worker| worker.block_on(in_write(worker.db(), work)))
    }

    fn load_master(&self, master: MasterId) -> Result<CachedMaster, Error> {
        let (cursors, catalog) = self.call(move |worker| {
            worker.block_on(async {
                let mut tx = worker.db().pool().begin().await.sql()?;
                let cursors = cache::cursors(&mut tx, master).await?;
                let catalog = cache::catalog(&mut tx, master).await?;
                tx.commit().await.sql()?;
                Ok((cursors, catalog))
            })
        })?;
        let (sessions, dropped) = self.load_sessions(master, None)?;
        let feed_cursor = cursors
            .iter()
            .find(|cursor| cursor.scope == CursorScope::Sessions)
            .map(|cursor| cursor.cursor);
        Ok(CachedMaster {
            feed_cursor,
            sessions,
            cursors,
            catalog,
            dropped,
        })
    }

    /// Reads and re-verifies sessions in a read snapshot, then drops the tampered
    /// ones and marks the rest used in a short write.
    fn load_sessions(&self, master: MasterId, only: Option<SessionId>) -> Result<Loaded, Error> {
        let stored = self.call(move |worker| {
            worker.block_on(async {
                let mut tx = worker.db().pool().begin().await.sql()?;
                let stored = events::read(&mut tx, master, only).await?;
                tx.commit().await.sql()?;
                Ok(stored)
            })
        })?;
        let mut sessions = Vec::with_capacity(stored.len());
        let mut dropped = Vec::new();
        for session in stored {
            let id = session.session;
            match session.verify() {
                Some(records) => sessions.push((id, records)),
                None => dropped.push(id),
            }
        }
        let used: Vec<SessionId> = sessions.iter().map(|(id, _)| *id).collect();
        let to_drop = dropped.clone();
        let now = now()?;
        self.write(move |tx| {
            Box::pin(async move {
                events::drop_sessions(tx, master, &to_drop).await?;
                events::touch(tx, master, &used, now).await
            })
        })?;
        Ok((sessions, dropped))
    }

    fn apply_write(&self, write: CacheWrite) -> Result<(), Error> {
        let now = now()?;
        match write {
            CacheWrite::Records {
                master,
                session,
                records,
            } => self.call(move |worker| {
                let limits = worker.limits();
                worker.block_on(in_write(worker.db(), move |tx| {
                    Box::pin(async move {
                        events::append(tx, master, session, &records, limits, now).await
                    })
                }))
            }),
            CacheWrite::FeedCursor { master, seq } => {
                self.cursor(master, CursorScope::Sessions, seq, now)
            }
            CacheWrite::Cursor {
                master,
                scope,
                cursor,
            } => self.cursor(master, scope, cursor, now),
            CacheWrite::DropSession { master, session } => self.write(move |tx| {
                Box::pin(async move { events::drop_sessions(tx, master, &[session]).await })
            }),
            CacheWrite::Catalog { master, row } => self.write(move |tx| {
                Box::pin(async move {
                    registry::require_active(tx, master).await?;
                    cache::put_catalog(tx, master, &row).await
                })
            }),
            CacheWrite::CatalogRemoved { master, key } => {
                self.write(move |tx| Box::pin(cache::remove_catalog(tx, master, key)))
            }
            CacheWrite::PurgeMaster { master } => {
                self.write(move |tx| Box::pin(cache::purge(tx, master)))
            }
            _ => Err(invalid("write", "cache write kind is not supported")),
        }
    }

    fn cursor(
        &self,
        master: MasterId,
        scope: CursorScope,
        cursor: u64,
        now: Timestamp,
    ) -> Result<(), Error> {
        self.write(move |tx| {
            Box::pin(async move {
                registry::require_active(tx, master).await?;
                cache::advance_cursor(tx, master, scope, cursor, now).await
            })
        })
    }
}

async fn in_write<T, F>(db: &SqliteDb, work: F) -> Result<T, Error>
where
    F: for<'t> FnOnce(&'t mut Tx) -> TxFuture<'t, T>,
{
    let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await.sql()?;
    let value = work(&mut tx).await?;
    tx.commit().await.sql()?;
    Ok(value)
}
