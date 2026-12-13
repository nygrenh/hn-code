//! Registry, durable outbox and cache through the real `client.db` adapter,
//! plus two masters on one runtime (S3-2 §10.7).

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use client_cache_sqlite::SqliteClientCache;
use client_state::{CacheWrite, CursorScope, OwnerInstance, StoredIntent};
use hn_code_client_runtime::re_exports::view::{
    ClientEvent, Delivery, Intent, IntentFailure, IntentStatus, MasterPhase, Mutation,
    ProfileParams, ProviderView, Q, SecretBytes, TurnOverrides, ViewSource,
};
use hn_code_client_runtime::re_exports::{
    ClientCache, ClientRegistry, MasterId, MasterState, OutboxStore, SessionId, Timestamp,
};
use hn_code_client_runtime::{
    ClientRuntime, EventStream, OutboxWriteState, RuntimeEvent, RuntimeStores,
};
use id_base::IdempotencyKey;
use key_store::KeyStore;
use protocol::{ClientBody, FeedCursor};
use tempfile::TempDir;
use tokio::sync::watch;

use crate::common::{
    BOUND, Fixture, assert_holds, bounded, config, deadline, phase, record, retry_window,
    wait_event, wait_for, wait_ready,
};
use crate::fake::{FEED_CURSOR, FakeMaster, Options, Seen};

/// A key store and a `client.db` in one temporary directory.
struct Store {
    fixture: Fixture,
    db: SqliteClientCache,
    /// Counts outbox puts that returned, by any runtime of this store.
    puts: watch::Sender<u64>,
    _dir: TempDir,
}

/// The `client.db` outbox, announcing each finished put.
struct Observed {
    db: SqliteClientCache,
    puts: watch::Sender<u64>,
    gate: Option<Arc<WriteGate>>,
    fail_put: bool,
}

struct WriteGate {
    released: (Mutex<bool>, Condvar),
    entered: watch::Sender<bool>,
}

impl WriteGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            released: (Mutex::new(false), Condvar::new()),
            entered: watch::Sender::new(false),
        })
    }

    fn hold(&self) {
        self.entered.send_replace(true);
        let (released, changed) = &self.released;
        let mut released = released.lock().unwrap();
        while !*released {
            released = changed.wait(released).unwrap();
        }
    }

    fn release(&self) {
        let (released, changed) = &self.released;
        *released.lock().unwrap() = true;
        changed.notify_all();
    }

    async fn wait_until_entered(&self) {
        let mut entered = self.entered.subscribe();
        tokio::time::timeout(BOUND, entered.wait_for(|entered| *entered))
            .await
            .expect("the outbox worker reached the gate in time")
            .unwrap();
    }
}

struct ReleaseGate(Arc<WriteGate>);

impl Drop for ReleaseGate {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl OutboxStore for Observed {
    fn put_intent(
        &self,
        owner: OwnerInstance,
        intent: &StoredIntent,
        now: Timestamp,
    ) -> Result<(), client_state::Error> {
        if let Some(gate) = &self.gate {
            gate.hold();
        }
        if self.fail_put {
            return Err(client_state::Error::port(
                "test-outbox",
                std::io::Error::other("injected outbox failure"),
            ));
        }
        let outcome = self.db.put_intent(owner, intent, now);
        self.puts.send_modify(|puts| *puts += 1);
        outcome
    }

    fn remove_intent(
        &self,
        owner: OwnerInstance,
        master: MasterId,
        key: IdempotencyKey,
    ) -> Result<(), client_state::Error> {
        self.db.remove_intent(owner, master, key)
    }

    fn heartbeat(&self, owner: OwnerInstance, now: Timestamp) -> Result<(), client_state::Error> {
        self.db.heartbeat(owner, now)
    }

    fn claim_intents(
        &self,
        owner: OwnerInstance,
        master: MasterId,
        now: Timestamp,
    ) -> Result<Vec<StoredIntent>, client_state::Error> {
        self.db.claim_intents(owner, master, now)
    }
}

impl Store {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = SqliteClientCache::open(&dir.path().join("client.db")).unwrap();
        Self {
            fixture: Fixture::new(),
            db,
            puts: watch::Sender::new(0),
            _dir: dir,
        }
    }

    fn stores_with(&self, gate: Option<Arc<WriteGate>>, fail_put: bool) -> RuntimeStores {
        RuntimeStores {
            registry: Some(Arc::new(self.db.clone())),
            outbox: Some(Arc::new(Observed {
                db: self.db.clone(),
                puts: self.puts.clone(),
                gate,
                fail_put,
            })),
            cache: Some(Box::new(self.db.clone())),
        }
    }

    async fn start(&self) -> (ClientRuntime, EventStream) {
        self.start_with(config(), None, false).await
    }

    async fn start_with(
        &self,
        config: hn_code_client_runtime::RuntimeConfig,
        gate: Option<Arc<WriteGate>>,
        fail_put: bool,
    ) -> (ClientRuntime, EventStream) {
        let keys: Arc<dyn KeyStore> = self.fixture.keys.clone();
        ClientRuntime::start(config, keys, self.stores_with(gate, fail_put))
            .await
            .unwrap()
    }

    /// Pairs `fake` and registers it in `client.db`.
    fn paired_with(&self, fake: &FakeMaster, auto_connect: bool) {
        self.fixture.paired_with(fake);
        self.db
            .upsert_master(&record(fake.key(), "fake", vec![fake.url()], auto_connect))
            .unwrap();
    }

    /// Waits until `count` outbox puts have returned.
    async fn wait_puts(&self, count: u64) {
        let mut puts = self.puts.subscribe();
        tokio::time::timeout(BOUND, puts.wait_for(|puts| *puts >= count))
            .await
            .expect("the outbox put finished in time")
            .unwrap();
    }

    /// Takes every stored entry of `fake` as a test owner, from a clock past the stale limit.
    fn take_entries(&self, fake: &FakeMaster) -> Vec<StoredIntent> {
        let later = Timestamp::now()
            .unwrap()
            .checked_add(Duration::from_secs(61))
            .unwrap();
        self.db
            .claim_intents(OwnerInstance::from_bytes([0xee; 16]), fake.id(), later)
            .unwrap()
    }
}

fn session(fake: &FakeMaster) -> Q<SessionId> {
    Q::new(fake.id(), crate::fake::SESSION)
}

fn turn(fake: &FakeMaster, text: &str) -> Intent {
    Intent::Mutate(Mutation::SendTurn {
        session: session(fake),
        markdown: text.to_owned(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    })
}

fn failure_of(
    event: RuntimeEvent,
    id: hn_code_client_runtime::re_exports::view::IntentId,
) -> Option<IntentFailure> {
    match event {
        RuntimeEvent::Client(ClientEvent::Intent {
            id: found,
            status: IntentStatus::Failed(failure),
            ..
        }) if found == id => Some(failure),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_masters_one_drops_while_the_other_stays_ready_and_each_resumes_from_its_own_cursor() {
    bounded(async {
        let mut first = FakeMaster::start(Options::default()).await;
        let mut second = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&first);
        fixture.paired_with(&second);
        let (runtime, _events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_for(&mut handle, |snapshot| {
            [first.id(), second.id()].iter().all(|master| {
                snapshot
                    .master(*master)
                    .is_some_and(|master| master.session_list().loaded)
            })
        })
        .await;
        for fake in [&mut first, &mut second] {
            let from = fake
                .expect(|seen| match seen {
                    Seen::Frame {
                        body: ClientBody::SubscribeSessionList(subscribe),
                        ..
                    } => Some(subscribe.from),
                    _ => None,
                })
                .await;
            assert_eq!(from, None);
        }
        first.drain();

        second.close_all();
        wait_for(&mut handle, |snapshot| {
            phase(snapshot, second.id()) != Some(MasterPhase::Ready)
        })
        .await;
        assert_eq!(
            phase(&handle.snapshot(), first.id()),
            Some(MasterPhase::Ready),
            "the other master is unaffected"
        );
        let resumed = second
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::SubscribeSessionList(subscribe),
                    ..
                } => Some(subscribe.from),
                _ => None,
            })
            .await;
        assert_eq!(resumed, Some(FeedCursor { seq: FEED_CURSOR }));
        wait_ready(&mut handle, second.id()).await;
        let untouched = first.drain();
        assert!(
            !untouched
                .iter()
                .any(|seen| matches!(seen, Seen::Accepted | Seen::Closed)),
            "the first master kept its connection: {untouched:?}"
        );
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lazy_master_connects_only_when_asked() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, false);
        let (runtime, _events) = store.start().await;
        let mut handle = runtime.handle();
        // Start applies auto-connect before returning; a dial would leave Disconnected first.
        assert_holds(
            &mut handle,
            |snapshot| phase(snapshot, fake.id()) == Some(MasterPhase::Disconnected),
            retry_window(),
            "no connection before Connect",
        )
        .await;
        assert!(fake.drain().is_empty(), "no connection before Connect");
        handle.intent(Intent::Connect(fake.id())).unwrap();
        wait_ready(&mut handle, fake.id()).await;
        let snapshot = handle.snapshot();
        let record = snapshot.master(fake.id()).unwrap().record().unwrap();
        assert!(!record.auto_connect);
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn warm_start_reads_the_cached_list_offline_and_resumes_from_the_cached_cursor() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, true);
        let (runtime, _events) = store.start().await;
        let mut handle = runtime.handle();
        wait_for(&mut handle, |snapshot| {
            snapshot
                .master(fake.id())
                .is_some_and(|master| master.session_list().loaded)
        })
        .await;
        runtime.shutdown(deadline()).await.unwrap();
        let cached = store.db.clone().load(fake.id()).unwrap();
        assert_eq!(cached.feed_cursor, Some(FEED_CURSOR));
        assert!(store.db.masters().unwrap()[0].last_ready_at.is_some());
        fake.drain();

        // Second run: the cache seeds the list and the feed resumes after it.
        let (runtime, mut events) = store.start().await;
        wait_event(&mut events, |event| match event {
            RuntimeEvent::Client(ClientEvent::CacheLoaded { master, .. }) => {
                (master == fake.id()).then_some(())
            }
            _ => None,
        })
        .await;
        let resumed = fake
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::SubscribeSessionList(subscribe),
                    ..
                } => Some(subscribe.from),
                _ => None,
            })
            .await;
        assert_eq!(resumed, Some(FeedCursor { seq: FEED_CURSOR }));
        runtime.shutdown(deadline()).await.unwrap();

        // Third run, master gone: the list still reads, marked as cached.
        fake.stop();
        let (runtime, _events) = store.start().await;
        let list = runtime
            .handle()
            .snapshot()
            .master(fake.id())
            .unwrap()
            .session_list()
            .clone();
        assert!(list.loaded);
        assert_eq!(list.source, ViewSource::Cache);
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_master_is_marked_revoked_and_its_cache_purged() {
    bounded(async {
        let fake = FakeMaster::start(Options {
            revoked: true,
            ..Options::default()
        })
        .await;
        let store = Store::new();
        store.paired_with(&fake, true);
        store
            .db
            .clone()
            .apply(CacheWrite::Cursor {
                master: fake.id(),
                scope: CursorScope::Sessions,
                cursor: 3,
            })
            .unwrap();
        let (runtime, _events) = store.start().await;
        let mut handle = runtime.handle();
        wait_for(&mut handle, |snapshot| {
            snapshot.master(fake.id()).is_some_and(|master| {
                master.connection().phase == MasterPhase::Revoked
                    && master
                        .record()
                        .is_some_and(|record| record.state == MasterState::Revoked)
            })
        })
        .await;
        runtime.shutdown(deadline()).await.unwrap();
        let records = store.db.masters().unwrap();
        assert_eq!(records.len(), 1, "the entry stays for display");
        assert_eq!(records[0].state, MasterState::Revoked);
        let cached = store.db.clone().load(fake.id()).unwrap();
        assert!(cached.cursors.is_empty() && cached.feed_cursor.is_none());

        // A revoked master is not dialled again; a dial would leave Revoked first.
        let (runtime, _events) = store.start().await;
        assert_holds(
            &mut runtime.handle(),
            |snapshot| phase(snapshot, fake.id()) == Some(MasterPhase::Revoked),
            retry_window(),
            "the revoked master stays revoked",
        )
        .await;
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secret_bearing_intents_are_never_written_to_the_outbox() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, false);
        let (runtime, mut events) = store.start().await;
        let handle = runtime.handle();
        let profile = handle
            .intent(Intent::Mutate(Mutation::AddProfile {
                master: fake.id(),
                name: String::from("p"),
                provider: ProviderView::OpenAi,
                model: String::from("gpt"),
                base_url: None,
                params: ProfileParams::default(),
                secret: Some(SecretBytes::new(b"sk-live-secret".to_vec())),
            }))
            .unwrap();
        let failure = wait_event(&mut events, |event| failure_of(event, profile)).await;
        assert_eq!(failure, IntentFailure::NotConnected);
        let invite = handle
            .intent(Intent::Mutate(Mutation::CreateInvite {
                master: fake.id(),
                label: String::from("phone"),
                ttl_s: 300,
            }))
            .unwrap();
        let failure = wait_event(&mut events, |event| failure_of(event, invite)).await;
        assert_eq!(failure, IntentFailure::NotConnected);
        handle.intent(turn(&fake, "kept")).unwrap();
        runtime.shutdown(deadline()).await.unwrap();
        let stored = store.take_entries(&fake);
        assert_eq!(stored.len(), 1, "only the turn is stored: {stored:?}");
        assert_eq!(stored[0].session, Some(crate::fake::SESSION));
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entries_of_a_dead_owner_are_taken_over_and_resent_with_their_key() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, false);
        let (runtime, _events) = store.start().await;
        runtime.handle().intent(turn(&fake, "orphaned")).unwrap();
        runtime.shutdown(deadline()).await.unwrap();
        let entry = store.take_entries(&fake).pop().unwrap();
        // Rewritten by an owner whose heartbeat stopped two minutes ago.
        let taker = OwnerInstance::from_bytes([0xee; 16]);
        store
            .db
            .remove_intent(taker, fake.id(), entry.idempotency_key)
            .unwrap();
        let dead = OwnerInstance::from_bytes([0xdd; 16]);
        let past = Timestamp::now()
            .unwrap()
            .checked_sub(Duration::from_secs(120))
            .unwrap();
        store.db.put_intent(dead, &entry, past).unwrap();

        store
            .db
            .upsert_master(&record(fake.key(), "fake", vec![fake.url()], true))
            .unwrap();
        let (runtime, _events) = store.start().await;
        let key = fake
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::EnqueueTurn(turn),
                    ..
                } => Some(turn.idempotency_key),
                _ => None,
            })
            .await;
        assert_eq!(key, entry.idempotency_key);
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_owner_keeps_its_entries_from_a_second_runtime() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, false);
        let (owner, _events) = store.start().await;
        let mut owner_handle = owner.handle();
        owner_handle.intent(turn(&fake, "mine")).unwrap();
        wait_for(&mut owner_handle, |snapshot| {
            snapshot
                .master(fake.id())
                .is_some_and(|master| master.outbox().len() == 1)
        })
        .await;
        store.wait_puts(1).await;
        // Start claims before it returns, and its snapshot shows the outcome.
        let (other, _events) = store.start().await;
        let snapshot = other.handle().snapshot();
        assert!(
            snapshot.master(fake.id()).unwrap().outbox().is_empty(),
            "a fresh heartbeat is not taken over"
        );
        other.shutdown(deadline()).await.unwrap();
        owner.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outbox_write_state_tracks_held_success_and_queue_rejection() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, false);
        let gate = WriteGate::new();
        let _release = ReleaseGate(Arc::clone(&gate));
        let (runtime, _events) = store
            .start_with(
                hn_code_client_runtime::RuntimeConfig {
                    store_queue: 1,
                    ..config()
                },
                Some(Arc::clone(&gate)),
                false,
            )
            .await;
        let mut handle = runtime.handle();
        let first = handle.intent(turn(&fake, "first")).unwrap();
        let _barrier = handle.snapshot_after_commands(deadline()).await.unwrap();
        gate.wait_until_entered().await;
        let second = handle.intent(turn(&fake, "second")).unwrap();
        let third = handle.intent(turn(&fake, "third")).unwrap();
        let _barrier = handle.snapshot_after_commands(deadline()).await.unwrap();
        let snapshot = handle.snapshot();
        assert_eq!(
            snapshot.outbox_write_state(first),
            Some(OutboxWriteState::AwaitingWrite)
        );
        assert_eq!(
            snapshot.outbox_write_state(second),
            Some(OutboxWriteState::AwaitingWrite)
        );
        assert_eq!(
            snapshot.outbox_write_state(third),
            Some(OutboxWriteState::Failed)
        );
        assert_eq!(snapshot.outbox_write_counts().unsafe_rows(), 3);

        gate.release();
        let snapshot = wait_for(&mut handle, |snapshot| {
            snapshot.outbox_write_state(first) == Some(OutboxWriteState::Durable)
                && snapshot.outbox_write_state(second) == Some(OutboxWriteState::Durable)
        })
        .await;
        assert_eq!(
            snapshot.outbox_write_state(third),
            Some(OutboxWriteState::Failed)
        );
        assert_eq!(snapshot.outbox_write_counts().durable, 2);
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_first_outbox_write_is_reported_as_unsafe() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, false);
        let (runtime, _events) = store.start_with(config(), None, true).await;
        let mut handle = runtime.handle();
        let id = handle.intent(turn(&fake, "first write fails")).unwrap();
        let snapshot = wait_for(&mut handle, |snapshot| {
            snapshot.outbox_write_state(id) == Some(OutboxWriteState::Failed)
        })
        .await;
        assert_eq!(snapshot.outbox_write_counts().failed, 1);
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_only_outbox_rows_are_classified_without_a_store_write() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, _events) = fixture.start(config()).await;
        let handle = runtime.handle();
        let id = handle.intent(turn(&fake, "memory only")).unwrap();
        let snapshot = handle.snapshot_after_commands(deadline()).await.unwrap();
        assert_eq!(
            snapshot.outbox_write_state(id),
            Some(OutboxWriteState::MemoryOnly)
        );
        assert_eq!(snapshot.outbox_write_counts().memory_only, 1);
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_outbox_receipt_after_master_removal_is_ignored() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let store = Store::new();
        store.paired_with(&fake, false);
        let gate = WriteGate::new();
        let _release = ReleaseGate(Arc::clone(&gate));
        let (runtime, _events) = store
            .start_with(config(), Some(Arc::clone(&gate)), false)
            .await;
        let handle = runtime.handle();
        handle
            .intent(turn(&fake, "removed while write is pending"))
            .unwrap();
        let _barrier = handle.snapshot_after_commands(deadline()).await.unwrap();
        gate.wait_until_entered().await;

        handle.remove_master(fake.id()).await.unwrap();
        let removed = handle.snapshot();
        assert!(removed.master(fake.id()).is_none());

        gate.release();
        runtime.shutdown(deadline()).await.unwrap();
        assert_eq!(handle.snapshot().version(), removed.version());
        assert!(handle.snapshot().master(fake.id()).is_none());
    })
    .await;
}
