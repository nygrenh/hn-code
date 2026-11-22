//! One client runtime per invocation: start, pick a master, wait for it, ask,
//! shut down.
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_runtime::re_exports::view::{Intent, IntentReply, IntentStatus, MasterPhase};
use client_runtime::re_exports::{KeyStore, MasterId};
use client_runtime::{ClientHandle, ClientRuntime, EventStream, MasterEntry, RuntimeEvent};
use client_state::re_exports::{DeviceId, IdempotencyKey, SessionId};
use client_state::view::{ClientEvent, ConflictResolution, IntentFailure, Q, SessionView};
use key_store::FileKeyStore;
use observe_base::tracing::{debug, warn};

use crate::config::Settings;
use crate::registry::{FileRegistry, create_private_dir};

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
    entries: Vec<MasterEntry>,
    timeout: Duration,
    /// `--idempotency-key`, used by the first change this invocation sends.
    idempotency_key: Option<IdempotencyKey>,
}

impl Client {
    /// Opens the key store and registry under the config directory and starts
    /// the runtime, which connects every registered master.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`] when the config directory, key store or
    /// registry cannot be used; [`ErrorKind::Runtime`] otherwise.
    pub(crate) async fn start(settings: &Settings) -> Result<Self, Error> {
        let dir = settings.dir().to_owned();
        let keys_path = settings.keys_path();
        let registry = Arc::new(FileRegistry::new(settings.registry_path()));
        let reader = Arc::clone(&registry);
        let (keys, entries) = blocking(move || {
            create_private_dir(&dir).map_err(|error| {
                cli_err!(
                    LocalStore,
                    format!("config directory {} cannot be created", dir.display()),
                    error
                )
            })?;
            let keys = FileKeyStore::open(&keys_path).map_err(|error| {
                cli_err!(
                    LocalStore,
                    format!("key store {} cannot be opened", keys_path.display()),
                    error
                )
            })?;
            Ok((keys, reader.entries()?))
        })
        .await?;
        let keys: Arc<dyn KeyStore> = Arc::new(keys);
        let (runtime, events) = ClientRuntime::start(settings.runtime(), keys, registry)
            .await
            .map_err(Error::runtime)?;
        Ok(Self {
            handle: runtime.handle(),
            watcher: runtime.handle(),
            runtime,
            events,
            entries,
            timeout: settings.timeout(),
            idempotency_key: settings.idempotency_key(),
        })
    }

    /// The runtime handle.
    pub(crate) const fn handle(&self) -> &ClientHandle {
        &self.handle
    }

    /// The event stream of this invocation.
    pub(crate) const fn events(&mut self) -> &mut EventStream {
        &mut self.events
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
        select(&self.entries, wanted)
    }

    /// Waits until `master` is connected and paired.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Pairing`] when the master does not know this device,
    /// [`ErrorKind::Unreachable`] for a terminal phase or no connection
    /// before the deadline.
    pub(crate) async fn ready(&mut self, master: MasterId) -> Result<(), Error> {
        let deadline = self.deadline();
        loop {
            let phase = self
                .handle
                .snapshot()
                .connection(master)
                .map(|view| view.phase);
            match phase {
                Some(MasterPhase::Ready) => return Ok(()),
                Some(MasterPhase::PairingRequired) => {
                    return Err(cli_err!(
                        Pairing,
                        "the master does not know this device; pair again with `tau masters add`"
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
                    return Err(cli_err!(Unreachable, "the peer is not the pinned master"));
                }
                _ => {}
            }
            tokio::select! {
                changed = self.watcher.changed() => {
                    changed.map_err(Error::runtime)?;
                }
                event = self.events.next() => {
                    if let Some(RuntimeEvent::WrongMasterKey { master: wrong }) = event
                        && wrong == master
                    {
                        return Err(cli_err!(Unreachable, "the peer is not the pinned master"));
                    }
                }
                () = tokio::time::sleep_until(deadline) => {
                    return Err(cli_err!(Unreachable, "the master could not be reached in time"));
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
        let deadline = self.deadline();
        let intent = match intent {
            Intent::Mutate(mutation) => match self.idempotency_key.take() {
                Some(key) => Intent::MutateKeyed { mutation, key },
                None => Intent::Mutate(mutation),
            },
            other => other,
        };
        debug!(?intent, "sending");
        let master = intent.master();
        let id = self.handle.intent(intent).map_err(Error::runtime)?;
        loop {
            let event = tokio::time::timeout_at(deadline, self.events.next())
                .await
                .map_err(|_elapsed| {
                    cli_err!(
                        Timeout,
                        "no answer in time; the request may still take effect"
                    )
                })?;
            match event {
                Some(RuntimeEvent::Client(ClientEvent::Intent { id: found, status }))
                    if found == id =>
                {
                    match status {
                        IntentStatus::Completed(reply) => return Ok(reply),
                        IntentStatus::Failed(failure) => {
                            return Err(Error::intent(&failure, self.own_device(master)));
                        }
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
                            return Err(Error::intent(
                                &IntentFailure::Conflict(failure),
                                self.own_device(master),
                            ));
                        }
                        _ => {}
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
            event = self.events.next() => event
                .map(|event| Update::Event(Box::new(event)))
                .ok_or_else(|| cli_err!(Runtime, "the client runtime stopped")),
        }
    }

    /// Says goodbye to masters and joins every task; failures are only logged.
    pub(crate) async fn shutdown(self) {
        if let Err(error) = self.runtime.shutdown(Instant::now() + SHUTDOWN_GRACE).await {
            warn!(%error, "client runtime did not stop cleanly");
        }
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
            "the master ended the session subscription; check the session id"
        )),
        ClientEvent::IntegrityFailed {
            session: failed, ..
        } if *failed == session => {
            Err(cli_err!(Runtime, "the session history failed verification"))
        }
        ClientEvent::UpgradeRequired { session: newer, .. } if *newer == session => {
            Err(cli_err!(Runtime, "this session needs a newer tau"))
        }
        _ => Ok(()),
    }
}

/// Picks a master from the registry; see [`Client::select_master`].
pub(crate) fn select(entries: &[MasterEntry], wanted: Option<&str>) -> Result<MasterId, Error> {
    let matches: Vec<&MasterEntry> = match wanted {
        None => entries.iter().collect(),
        Some(wanted) => entries
            .iter()
            .filter(|entry| entry.label() == wanted || entry.id().to_string().starts_with(wanted))
            .collect(),
    };
    match (matches.as_slice(), wanted) {
        ([entry], _) => Ok(entry.id()),
        ([], None) => Err(cli_err!(
            Usage,
            "no master is registered; pair with `tau masters add`"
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
