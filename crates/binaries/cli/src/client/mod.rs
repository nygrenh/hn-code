//! One client runtime per invocation: start, pick a master, wait for it, ask,
//! shut down.
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_runtime::re_exports::view::{Intent, IntentReply, IntentStatus, MasterPhase};
use client_runtime::re_exports::{KeyStore, MasterId, RegistryRecord};
use client_runtime::{ClientHandle, ClientRuntime, EventStream, LocalStoreOperation, RuntimeEvent};
use client_state::re_exports::{DeviceId, IdempotencyKey, SessionId};
use client_state::view::{
    ClientEvent, ConflictResolution, IntentFailure, Q, SessionView, ViewSource,
};
use key_store::FileKeyStore;
use observe_base::tracing::{debug, warn};

use crate::config::Settings;
use crate::store::{StartConnect, Store};

/// How long shutdown waits for goodbyes and task joins.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// A started runtime plus the event stream this invocation reads.
#[derive(Debug)]
pub(crate) struct Client {
    runtime: ClientRuntime,
    handle: ClientHandle,
    /// A handle used only to wait for snapshot changes.
    watcher: ClientHandle,
    events: EventStream,
    store: Store,
    records: Vec<RegistryRecord>,
    timeout: Duration,
    /// `--idempotency-key`, used by the first change this invocation sends.
    idempotency_key: Option<IdempotencyKey>,
    warnings: Warnings,
}

/// Where local-store warnings go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Warnings {
    /// One line on stderr.
    Text,
    /// One JSON object on stderr.
    Json,
    /// The caller shows them itself.
    Caller,
}

/// Where a master's session rows come from once [`Client::ready_or_cached`] returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reach {
    /// Connected and paired.
    Online,
    /// Unreachable, but the offline cache holds its session list.
    Cached,
}

/// Whether [`Client::ready_or_cached`] may settle for the offline cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Offline {
    /// Only a ready connection will do.
    Refuse,
    /// Cached session rows will do once a connection attempt failed.
    UseCache,
}

impl Client {
    /// Opens the key store and `client.db` under the config directory and
    /// starts the runtime, which connects every auto-connect master, or with
    /// `--master` only the one it names.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`] when the config directory, key store or
    /// client database cannot be used; [`ErrorKind::Runtime`] otherwise.
    pub(crate) async fn start(settings: &Settings) -> Result<Self, Error> {
        let keys_path = settings.keys_path();
        let opened = settings.clone();
        let (keys, store, records) = blocking(move || {
            let store = Store::open(&opened)?;
            let keys = FileKeyStore::open(&keys_path).map_err(|error| {
                cli_err!(
                    LocalStore,
                    format!("key store {} cannot be opened", keys_path.display()),
                    error
                )
            })?;
            let records = store.masters()?;
            Ok((keys, store, records))
        })
        .await?;
        let keys: Arc<dyn KeyStore> = Arc::new(keys);
        let start = match settings.master() {
            Some(wanted) => StartConnect::Only(select(&records, Some(wanted)).ok()),
            None => StartConnect::Registered,
        };
        let stores = store.runtime_stores(start);
        let started = ClientRuntime::start(settings.runtime(), keys, stores).await;
        let (runtime, events) = match started {
            Ok(started) => started,
            Err(error) => {
                close(store).await;
                return Err(Error::runtime(error));
            }
        };
        let warnings = if settings.json() {
            Warnings::Json
        } else {
            Warnings::Text
        };
        Ok(Self {
            handle: runtime.handle(),
            watcher: runtime.handle(),
            runtime,
            events,
            store,
            records,
            timeout: settings.timeout(),
            idempotency_key: settings.idempotency_key(),
            warnings,
        })
    }

    /// Sends local-store warnings to `warnings` from now on.
    pub(crate) const fn set_warnings(&mut self, warnings: Warnings) {
        self.warnings = warnings;
    }

    /// The registry as it was at start.
    pub(crate) fn records(&self) -> &[RegistryRecord] {
        &self.records
    }

    /// The runtime handle.
    pub(crate) const fn handle(&self) -> &ClientHandle {
        &self.handle
    }

    /// The next runtime event; a local-store failure is also reported as a
    /// warning unless the caller shows it. `None` once the runtime stopped.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe: no event is lost when the future is dropped.
    pub(crate) async fn next_event(&mut self) -> Option<RuntimeEvent> {
        next_warned(&mut self.events, self.warnings, &self.records).await
    }

    /// The registry label of `master`.
    pub(crate) fn label(&self, master: MasterId) -> Option<String> {
        label_of(&self.records, master)
    }

    /// The "could not be reached" message for `master`, with its address and a fix.
    fn unreachable_text(&self, master: MasterId, timed_out: bool) -> String {
        unreachable_message(
            self.records
                .iter()
                .find(|record| record.master_id() == master),
            timed_out,
        )
    }

    /// A deadline one timeout from now.
    pub(crate) fn deadline(&self) -> tokio::time::Instant {
        tokio::time::Instant::now() + self.timeout
    }

    /// The registered master named by `wanted` (a label or an id prefix), or
    /// the only one when `wanted` is `None`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Usage`] when none or several match.
    pub(crate) fn select_master(&self, wanted: Option<&str>) -> Result<MasterId, Error> {
        select(&self.records, wanted)
    }

    /// Waits until `master` is connected and paired.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Pairing`] when the master does not know this device,
    /// [`ErrorKind::Unreachable`] for a terminal phase, a failed connection
    /// attempt or no connection before the deadline.
    pub(crate) async fn ready(&mut self, master: MasterId) -> Result<(), Error> {
        match self.ready_or_cached(master, Offline::Refuse).await? {
            Reach::Online => Ok(()),
            Reach::Cached => Err(cli_err!(Unreachable, self.unreachable_text(master, true))),
        }
    }

    /// As [`Client::ready`]; with [`Offline::UseCache`] an unreachable master
    /// whose session list the offline cache holds is [`Reach::Cached`] once a
    /// connection attempt failed or the deadline passed. Without that cache a
    /// failed attempt is [`ErrorKind::Unreachable`] at once. A master that does
    /// not connect on start is connected now.
    ///
    /// # Errors
    ///
    /// As [`Client::ready`].
    pub(crate) async fn ready_or_cached(
        &mut self,
        master: MasterId,
        offline: Offline,
    ) -> Result<Reach, Error> {
        let deadline = self.deadline();
        let mut asked = false;
        loop {
            let snapshot = self.handle.snapshot();
            let cached = offline == Offline::UseCache
                && snapshot.master(master).is_some_and(|view| {
                    let list = view.session_list();
                    list.loaded && list.source == ViewSource::Cache
                });
            let phase = snapshot.connection(master).map(|view| view.phase);
            if phase == Some(MasterPhase::Disconnected) && !asked {
                asked = true;
                self.handle
                    .intent(Intent::Connect(master))
                    .map_err(Error::runtime)?;
            }
            // A failed attempt settles it: retrying until the deadline only delays the answer.
            if matches!(phase, Some(MasterPhase::Backoff { .. })) {
                if cached {
                    return Ok(Reach::Cached);
                }
                return Err(cli_err!(Unreachable, self.unreachable_text(master, false)));
            }
            match phase {
                Some(MasterPhase::Ready) => return Ok(Reach::Online),
                Some(MasterPhase::PairingRequired) => {
                    return Err(cli_err!(
                        Pairing,
                        "the master does not know this device; pair again with `hn-code masters add`"
                    ));
                }
                Some(MasterPhase::Revoked) => {
                    return Err(cli_err!(
                        Unreachable,
                        "this device was revoked by the master"
                    ));
                }
                Some(MasterPhase::VersionMismatch { .. }) => {
                    return Err(cli_err!(
                        Unreachable,
                        "the master speaks an incompatible protocol version"
                    ));
                }
                Some(MasterPhase::WrongMaster) => {
                    return Err(cli_err!(Unreachable, "the master identity does not match"));
                }
                Some(
                    MasterPhase::Disconnected
                    | MasterPhase::Connecting
                    | MasterPhase::Handshaking
                    | MasterPhase::Negotiating
                    | MasterPhase::Pairing
                    | MasterPhase::Backoff { .. },
                )
                | None => {}
            }
            tokio::select! {
                changed = self.watcher.changed() => {
                    changed.map_err(Error::runtime)?;
                }
                event = next_warned(&mut self.events, self.warnings, &self.records) => {
                    if let Some(RuntimeEvent::WrongMasterKey { master: wrong }) = event
                        && wrong == master
                    {
                        return Err(cli_err!(Unreachable, "the master identity does not match"));
                    }
                }
                () = tokio::time::sleep_until(deadline) => {
                    if cached {
                        return Ok(Reach::Cached);
                    }
                    return Err(cli_err!(Unreachable, self.unreachable_text(master, true)));
                }
            }
        }
    }

    /// Sends `intent` and waits for its final status. The first change sent
    /// carries `--idempotency-key` when one was given.
    ///
    /// # Errors
    ///
    /// The translated [`IntentFailure`](client_state::view::IntentFailure);
    /// [`ErrorKind::Timeout`] when no final status arrives before the deadline;
    /// a change may still be applied then.
    pub(crate) async fn request(&mut self, intent: Intent) -> Result<IntentReply, Error> {
        let master = intent.master();
        let change = match &intent {
            Intent::Mutate(mutation) | Intent::MutateKeyed { mutation, .. } => {
                Some(mutation.kind())
            }
            Intent::Connect(..)
            | Intent::Disconnect(..)
            | Intent::Pair { .. }
            | Intent::Read(..)
            | Intent::OpenSession { .. }
            | Intent::CloseSession(..)
            | Intent::SubscribeAttention(..)
            | Intent::UnsubscribeAttention(..)
            | Intent::OpenQueue { .. }
            | Intent::CloseQueue(..)
            | Intent::DiscardFailedDraft { .. }
            | Intent::ResolveConflict { .. } => None,
            Intent::ProbeLocalModels { .. }
            | Intent::SetSessionDefaults { .. }
            | Intent::SetModelServer { .. }
            | Intent::ChangeEnvironment { .. } => None,
        };
        self.outcome(intent)
            .await?
            .map_err(|failure| Error::intent(&failure, self.own_device(master), change))
    }

    /// As [`Client::request`], with a refusal by the master as a value.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Timeout`] as there; [`ErrorKind::Runtime`] when this client fails.
    pub(crate) async fn outcome(
        &mut self,
        intent: Intent,
    ) -> Result<Result<IntentReply, IntentFailure>, Error> {
        let deadline = self.deadline();
        let intent = match intent {
            Intent::Mutate(mutation) => match self.idempotency_key.take() {
                Some(key) => Intent::MutateKeyed { mutation, key },
                None => Intent::Mutate(mutation),
            },
            other @ (Intent::Connect(..)
            | Intent::Disconnect(..)
            | Intent::Pair { .. }
            | Intent::MutateKeyed { .. }
            | Intent::Read(..)
            | Intent::OpenSession { .. }
            | Intent::CloseSession(..)
            | Intent::SubscribeAttention(..)
            | Intent::UnsubscribeAttention(..)
            | Intent::OpenQueue { .. }
            | Intent::CloseQueue(..)
            | Intent::DiscardFailedDraft { .. }
            | Intent::ResolveConflict { .. }) => other,
            other @ (Intent::ProbeLocalModels { .. }
            | Intent::SetSessionDefaults { .. }
            | Intent::SetModelServer { .. }
            | Intent::ChangeEnvironment { .. }) => other,
        };
        debug!(?intent, "sending");
        let master = intent.master();
        let id = self.handle.intent(intent).map_err(Error::runtime)?;
        loop {
            let event = tokio::time::timeout_at(deadline, self.next_event())
                .await
                .map_err(|_elapsed| {
                    cli_err!(
                        Timeout,
                        "no answer in time; the request may still take effect"
                    )
                })?;
            match event {
                Some(RuntimeEvent::Client(ClientEvent::Intent {
                    id: found, status, ..
                })) if found == id => {
                    match status {
                        IntentStatus::Completed(reply) => return Ok(Ok(reply)),
                        IntentStatus::Failed(failure) => return Ok(Err(failure)),
                        // Rebases ran out: drop the held change so nothing lingers.
                        IntentStatus::Conflict(failure) => {
                            let discard = Intent::ResolveConflict {
                                master,
                                intent: id,
                                resolution: ConflictResolution::Discard,
                            };
                            if let Err(error) = self.handle.intent(discard) {
                                warn!(%error, "conflicted change could not be discarded");
                            }
                            return Ok(Err(IntentFailure::Conflict(failure)));
                        }
                        IntentStatus::Queued | IntentStatus::Uncertain => {}
                    }
                }
                Some(RuntimeEvent::Resync { .. }) => {
                    return Err(cli_err!(
                        Runtime,
                        "the client fell behind; the outcome is unknown"
                    ));
                }
                None => return Err(cli_err!(Runtime, "the client runtime stopped")),
                Some(_) => {}
            }
        }
    }

    /// This device's id on `master`, once connected.
    pub(crate) fn own_device(&self, master: MasterId) -> Option<DeviceId> {
        self.handle
            .snapshot()
            .connection(master)
            .and_then(|view| view.device.as_ref())
            .map(|device| device.id)
    }

    /// Calls `on_view` with `session`'s latest view after every change until
    /// it returns `Some`. Has no deadline; the caller selects against its own.
    ///
    /// # Errors
    ///
    /// What `on_view` returns; [`ErrorKind::Rejected`] when the master ends
    /// the subscription for good, [`ErrorKind::Runtime`] for a history that
    /// fails verification or needs a newer client, or a stopped runtime.
    pub(crate) async fn watch_session<T>(
        &mut self,
        session: Q<SessionId>,
        on_view: impl FnMut(&SessionView) -> Result<Option<T>, Error>,
    ) -> Result<T, Error> {
        self.watch_session_with(session, |_event| Ok(()), on_view)
            .await
    }

    /// As [`Client::watch_session`], also calling `on_event` with every
    /// runtime event in arrival order, before the session-ending check.
    ///
    /// # Errors
    ///
    /// As [`Client::watch_session`], plus what `on_event` returns.
    pub(crate) async fn watch_session_with<T>(
        &mut self,
        session: Q<SessionId>,
        mut on_event: impl FnMut(&RuntimeEvent) -> Result<(), Error>,
        mut on_view: impl FnMut(&SessionView) -> Result<Option<T>, Error>,
    ) -> Result<T, Error> {
        loop {
            let snapshot = self.handle.snapshot();
            if let Some(view) = snapshot.session(session)
                && let Some(done) = on_view(view)?
            {
                return Ok(done);
            }
            if let Update::Event(event) = self.next_update().await? {
                on_event(&event)?;
                if let RuntimeEvent::Client(event) = event.as_ref() {
                    session_failure(session, event)?;
                }
            }
        }
    }

    /// Waits for the next runtime event or published snapshot.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Runtime`] once the runtime has stopped.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe: no event is lost when the future is dropped.
    pub(crate) async fn next_update(&mut self) -> Result<Update, Error> {
        tokio::select! {
            changed = self.watcher.changed() => {
                changed.map_err(Error::runtime)?;
                Ok(Update::Snapshot)
            }
            event = next_warned(&mut self.events, self.warnings, &self.records) => event
                .map(|event| Update::Event(Box::new(event)))
                .ok_or_else(|| cli_err!(Runtime, "the client runtime stopped")),
        }
    }

    /// Says goodbye to masters, joins every task and closes `client.db`;
    /// failures are only logged.
    pub(crate) async fn shutdown(self) {
        if let Err(error) = self.runtime.shutdown(Instant::now() + SHUTDOWN_GRACE).await {
            warn!(%error, "client runtime did not stop cleanly");
        }
        close(self.store).await;
    }
}

/// What woke [`Client::next_update`].
#[derive(Debug)]
pub(crate) enum Update {
    /// A runtime event, boxed to keep the enum small.
    Event(Box<RuntimeEvent>),
    /// A newer snapshot was published.
    Snapshot,
}

/// Ends a session watch on events that stop the session for good.
pub(crate) fn session_failure(session: Q<SessionId>, event: &ClientEvent) -> Result<(), Error> {
    match event {
        ClientEvent::SessionGone { session: gone } if *gone == session => Err(cli_err!(
            Rejected,
            "the master stopped sending session updates"
        )),
        ClientEvent::IntegrityFailed {
            session: failed, ..
        } if *failed == session => {
            Err(cli_err!(Runtime, "the session history failed verification"))
        }
        ClientEvent::UpgradeRequired { session: newer, .. } if *newer == session => {
            Err(cli_err!(Runtime, "this session needs a newer hn-code"))
        }
        ClientEvent::Connection { .. }
        | ClientEvent::PairingRequired { .. }
        | ClientEvent::Paired { .. }
        | ClientEvent::PairingFailed { .. }
        | ClientEvent::OutboxVolatile { .. }
        | ClientEvent::CacheLoaded { .. }
        | ClientEvent::Intent { .. }
        | ClientEvent::SessionListChanged { .. }
        | ClientEvent::Session { .. }
        | ClientEvent::IntegrityFailed { .. }
        | ClientEvent::UpgradeRequired { .. }
        | ClientEvent::UpgradeRequiredByFrame { .. }
        | ClientEvent::SessionGone { .. }
        | ClientEvent::Protocol { .. }
        | ClientEvent::Attention { .. }
        | ClientEvent::Notify(_)
        | ClientEvent::QueueChanged { .. } => Ok(()),
    }
}

/// Picks a master from the registry; see [`Client::select_master`].
pub(crate) fn select(records: &[RegistryRecord], wanted: Option<&str>) -> Result<MasterId, Error> {
    let matches: Vec<&RegistryRecord> = match wanted {
        None => records.iter().collect(),
        Some(wanted) => records
            .iter()
            .filter(|record| {
                record.label == wanted || record.master_id().to_string().starts_with(wanted)
            })
            .collect(),
    };
    match (matches.as_slice(), wanted) {
        ([record], _) => Ok(record.master_id()),
        ([], None) => Err(cli_err!(
            Usage,
            "no master is registered; run `hn-code setup` or pair with `hn-code masters add`"
        )),
        ([], Some(wanted)) => Err(cli_err!(
            Usage,
            format!("no registered master matches {wanted}")
        )),
        (_, None) => Err(cli_err!(
            Usage,
            "several masters are registered; choose one with --master"
        )),
        (_, Some(wanted)) => Err(cli_err!(
            Usage,
            format!("several masters match {wanted}; use more of the id")
        )),
    }
}

/// The warning a local-store failure prints, without the `hn-code: ` prefix.
pub(crate) fn local_store_warning(
    label: Option<&str>,
    operation: LocalStoreOperation,
    message: &str,
) -> String {
    let what = match operation {
        LocalStoreOperation::SaveCredential => "saving the device key",
        LocalStoreOperation::SaveEntry => "saving the master entry",
        LocalStoreOperation::Forget => "forgetting the master",
        LocalStoreOperation::Load => "loading local data",
        LocalStoreOperation::CacheWrite => "writing the offline cache",
        LocalStoreOperation::OutboxWrite => "writing the outbox",
        LocalStoreOperation::RegistryWrite => "updating the master registry",
        LocalStoreOperation::Heartbeat => "refreshing the outbox owner",
        LocalStoreOperation::Claim => "claiming stored changes",
        LocalStoreOperation::QueueFull => "queueing a local write",
        _ => "a local write",
    };
    match label {
        Some(label) => format!("warning: {what} failed for {label}: {message}"),
        None => format!("warning: {what} failed: {message}"),
    }
}

/// Stable snake-case name of a local-store operation, for `--json`.
pub(crate) const fn operation_name(operation: LocalStoreOperation) -> &'static str {
    match operation {
        LocalStoreOperation::SaveCredential => "save_credential",
        LocalStoreOperation::SaveEntry => "save_entry",
        LocalStoreOperation::Forget => "forget",
        LocalStoreOperation::Load => "load",
        LocalStoreOperation::CacheWrite => "cache_write",
        LocalStoreOperation::OutboxWrite => "outbox_write",
        LocalStoreOperation::RegistryWrite => "registry_write",
        LocalStoreOperation::Heartbeat => "heartbeat",
        LocalStoreOperation::Claim => "claim",
        LocalStoreOperation::QueueFull => "queue_full",
        _ => "store_write",
    }
}

/// Names the master and its address and says what to do about it.
pub(crate) fn unreachable_message(record: Option<&RegistryRecord>, timed_out: bool) -> String {
    let when = if timed_out { " in time" } else { "" };
    let Some(record) = record else {
        return format!("the master could not be reached{when}");
    };
    let address = record.endpoints.first().map_or("", String::as_str);
    let fix = if is_loopback(address) {
        "it runs on this machine; start it with `hn-code master start`"
    } else {
        "check your network connection and that the master is running"
    };
    format!(
        "the master \"{}\" could not be reached{when} at {address}; {fix}",
        record.label
    )
}

pub(crate) fn is_loopback(endpoint: &str) -> bool {
    let host = endpoint
        .split_once("://")
        .map_or(endpoint, |(_, rest)| rest);
    ["127.", "localhost", "[::1]"]
        .iter()
        .any(|prefix| host.starts_with(prefix))
}

fn label_of(records: &[RegistryRecord], master: MasterId) -> Option<String> {
    records
        .iter()
        .find(|record| record.master_id() == master)
        .map(|record| record.label.clone())
}

/// The next event of `events`, warning about local-store failures. Cancel-safe.
async fn next_warned(
    events: &mut EventStream,
    warnings: Warnings,
    records: &[RegistryRecord],
) -> Option<RuntimeEvent> {
    let event = events.next().await;
    if let Some(RuntimeEvent::LocalStoreFailed {
        master,
        operation,
        message,
    }) = &event
    {
        let label = master.and_then(|master| label_of(records, master));
        warn_local_store(warnings, label, *operation, message);
    }
    event
}

fn warn_local_store(
    warnings: Warnings,
    label: Option<String>,
    operation: LocalStoreOperation,
    message: &str,
) {
    match warnings {
        Warnings::Text => {
            eprintln!(
                "hn-code: {}",
                local_store_warning(label.as_deref(), operation, message)
            );
        }
        Warnings::Json => {
            let value = serde_json::json!({
                "warning": {
                    "kind": "local_store",
                    "operation": operation_name(operation),
                    "master": label,
                    "message": message,
                }
            });
            eprintln!("{value}");
        }
        Warnings::Caller => {}
    }
}

/// Closes `client.db` off the async workers once nothing else uses it.
async fn close(store: Store) {
    let closed = tokio::task::spawn_blocking(move || store.close()).await;
    if let Err(error) = closed {
        warn!(%error, "client database close task failed");
    }
}

/// Runs blocking file work off the async workers.
pub(crate) async fn blocking<T, F>(work: F) -> Result<T, Error>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, Error> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| cli_err!(Runtime, "blocking task failed", error))?
}
