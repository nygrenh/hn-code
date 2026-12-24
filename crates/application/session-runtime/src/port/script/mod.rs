//! What one script holds: branch reads, its store and its printed output.
use crate::prelude::*;

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent::{
    OutputWrite, ScriptOutput, ScriptStore, StoreKey, StoreOp, StoreValue, re_exports::BoxFuture,
};
use event_records::{MAX_BLOB_BYTES, SEEN_FILES_MEDIA_TYPE, SeenFilesUpdate};
use runtime_base::TaskOwner;
use session::{
    SessionDb,
    re_exports::{BlobDigest, BlobRef, MediaType, ToolCallId, ToolCapture, TurnId},
};
use tokio::{
    sync::Notify,
    time::{Instant, timeout},
};
use turn_engine::{ScriptResources, ScriptSeal};

use crate::{
    SessionBlobs, SessionSpool,
    script_files::{SeenFiles, SessionFiles},
};

use super::{ActorTurnPort, ChildMessage, operation::CallOperations, port_error};

mod capture;
mod manifest;
mod reads;

const MAX_OUTPUT: usize = agent::MAX_SCRIPT_OUTPUT_BYTES as usize;

#[derive(Default)]
struct State {
    store: manifest::Manifest,
    changed: bool,
    printed: Vec<u8>,
    total: u64,
    captured: usize,
    capped: bool,
    sealed: bool,
}

pub(super) struct Resources {
    parent: ToolCallId,
    turn: TurnId,
    db: Arc<dyn SessionDb>,
    requests: tokio::sync::mpsc::Sender<ChildMessage>,
    blobs: Arc<dyn SessionBlobs>,
    spool: Arc<dyn SessionSpool>,
    deadline: Duration,
    state: Arc<Mutex<State>>,
    ready: Arc<Notify>,
    writer: tokio::sync::Mutex<TaskOwner>,
    files: SessionFiles,
}

impl Resources {
    pub(super) async fn new(
        port: &ActorTurnPort,
        parent: ToolCallId,
    ) -> Result<Self, turn_engine::Error> {
        let manifest = timeout(port.store_deadline, port.db.store_manifest(port.turn))
            .await
            .map_err(|_elapsed| port_error("manifest read timed out"))?
            .map_err(|source| turn_engine::Error::port("manifest read failed", source))?;
        let mut state = State::default();
        if let Some(blob) = manifest {
            let bytes = read_branch_blob(port, &blob, manifest::MAX_BYTES).await?;
            state.store = manifest::Manifest::decode(&bytes)
                .map_err(|source| turn_engine::Error::port("invalid manifest", source))?;
        }
        let seen = seen_files(port).await?;
        let spool = timeout(port.store_deadline, port.spools.open(parent.into()))
            .await
            .map_err(|_elapsed| port_error("script spool open timed out"))?
            .map_err(|source| turn_engine::Error::port("script spool open failed", source))?;
        let operations = {
            let mut slots = port.slot();
            let slot = slots.entry(parent).or_default();
            slot.spool = Some(Arc::clone(&spool));
            CallOperations::of(slot, &port.operations)
        };
        let files = port.files.open(parent, Box::new(operations), seen);
        let state = Arc::new(Mutex::new(state));
        let ready = Arc::new(Notify::new());
        let mut writer = TaskOwner::new("script-output", NonZeroUsize::MIN);
        let capture = capture::CaptureWriter {
            parent,
            state: Arc::clone(&state),
            ready: Arc::clone(&ready),
            spool: Arc::clone(&spool),
            live: Arc::clone(&port.live),
            deadline: port.store_deadline,
        };
        port.live.open_output(parent.into());
        writer
            .spawn("capture", move |_| capture.run())
            .map_err(|source| turn_engine::Error::port("script capture not started", source))?;
        Ok(Self {
            parent,
            turn: port.turn,
            db: Arc::clone(&port.db),
            requests: port.requests.clone(),
            blobs: Arc::clone(&port.blobs),
            spool,
            deadline: port.store_deadline,
            state,
            ready,
            writer: tokio::sync::Mutex::new(writer),
            files,
        })
    }

    /// Stores state of the branch, which the script's completion then names.
    async fn stage_blob(
        &self,
        media_type: &str,
        bytes: Vec<u8>,
    ) -> Result<BlobRef, turn_engine::Error> {
        let media = MediaType::new(media_type)
            .map_err(|source| turn_engine::Error::port("branch data media type failed", source))?;
        timeout(self.deadline, self.blobs.put(media, bytes))
            .await
            .map_err(|_elapsed| port_error("branch data write timed out"))?
            .map_err(|source| turn_engine::Error::port("branch data write failed", source))
    }
}

/// Reads a whole blob that holds state of the branch, and checks it.
async fn read_branch_blob(
    port: &ActorTurnPort,
    blob: &BlobRef,
    max_bytes: usize,
) -> Result<Vec<u8>, turn_engine::Error> {
    let read = port.blobs.read_prefix(blob, max_bytes);
    let bytes = timeout(port.store_deadline, read)
        .await
        .map_err(|_elapsed| port_error("branch data read timed out"))?
        .map_err(|source| turn_engine::Error::port("branch data read failed", source))?
        .ok_or_else(|| port_error("branch data missing"))?;
    if bytes.len() as u64 != blob.size || BlobDigest::of(&bytes) != blob.digest {
        return Err(port_error("branch data integrity failure"));
    }
    Ok(bytes)
}

/// What the branch of the running turn has seen of the project's files.
async fn seen_files(port: &ActorTurnPort) -> Result<SeenFiles, turn_engine::Error> {
    let record = timeout(port.store_deadline, port.db.seen_files(port.turn))
        .await
        .map_err(|_elapsed| port_error("seen files read timed out"))?
        .map_err(|source| turn_engine::Error::port("seen files read failed", source))?;
    let stored = match &record.blob {
        Some(blob) => {
            let bytes = read_branch_blob(port, blob, MAX_BLOB_BYTES as usize).await?;
            let stored = event_records::SeenFiles::decode(&bytes)
                .map_err(|source| turn_engine::Error::port("invalid seen files", source))?;
            Some(stored)
        }
        None => None,
    };
    SeenFiles::restore(stored.as_ref(), record.lost)
        .map_err(|source| turn_engine::Error::port("invalid seen files", source))
}

fn rejected() -> agent::Error {
    agent::Error::new(
        agent::ErrorKind::InvalidRequest,
        "script data unavailable or invalid",
    )
}

impl ScriptStore for Resources {
    fn load<'a>(
        &'a self,
        key: &'a StoreKey,
    ) -> BoxFuture<'a, Result<Option<StoreValue>, agent::Error>> {
        Box::pin(async move {
            let state = self.state.lock().map_err(|_poisoned| rejected())?;
            state
                .store
                .get(key)
                .map(|value| StoreValue::try_new(value.to_vec()))
                .transpose()
        })
    }

    fn stage(&self, op: StoreOp) -> Result<(), agent::Error> {
        let mut state = self.state.lock().map_err(|_poisoned| rejected())?;
        if state.sealed {
            return Err(rejected());
        }
        state.changed |= match op {
            StoreOp::Put { key, value } => state.store.set(&key, value.as_bytes())?,
            StoreOp::Delete { key } => state.store.delete(&key)?,
        };
        Ok(())
    }
}

impl ScriptOutput for Resources {
    fn print(&self, text: &str) -> OutputWrite {
        let Ok(mut state) = self.state.lock() else {
            return OutputWrite::Truncated;
        };
        if state.sealed {
            return OutputWrite::Truncated;
        }
        state.total = state.total.saturating_add(text.len() as u64);
        if state.capped {
            return OutputWrite::Truncated;
        }
        let mut len = text.len().min(MAX_OUTPUT - state.captured);
        while !text.is_char_boundary(len) {
            len -= 1;
        }
        state
            .printed
            .extend_from_slice(text.as_bytes().get(..len).unwrap_or_default());
        state.captured += len;
        state.capped |= len != text.len();
        self.ready.notify_one();
        if state.capped {
            OutputWrite::Truncated
        } else {
            OutputWrite::Accepted
        }
    }
}

impl ScriptResources for Resources {
    fn files(&self) -> Option<&dyn agent::ScriptFiles> {
        Some(&self.files)
    }

    fn ledger(&self) -> Option<&dyn agent::ReadLedger> {
        Some(self.files.seen())
    }

    fn seal(&self, success: bool) -> BoxFuture<'_, Result<ScriptSeal, turn_engine::Error>> {
        Box::pin(async move {
            let (size, total, manifest) = {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_poisoned| port_error("script state failed"))?;
                if state.sealed {
                    return Err(port_error("script already sealed"));
                }
                state.sealed = true;
                let manifest = if success && state.changed {
                    Some(state.store.encode().map_err(|source| {
                        turn_engine::Error::port("manifest encoding failed", source)
                    })?)
                } else {
                    None
                };
                (state.captured as u64, state.total, manifest)
            };
            self.ready.notify_one();
            let report = self
                .writer
                .lock()
                .await
                .shutdown((Instant::now() + self.deadline).into_std())
                .await;
            report
                .into_result()
                .map_err(|source| turn_engine::Error::port("script capture failed", source))?;
            let published = timeout(self.deadline, self.spool.publish())
                .await
                .map_err(|_elapsed| port_error("script spool publish timed out"))?
                .map_err(|source| {
                    turn_engine::Error::port("script spool publish failed", source)
                })?;
            let capped = published.truncated() || size < total;
            let output =
                agent::BlobRef::try_new(published.digest(), published.size(), "text/plain")
                    .map_err(|source| {
                        turn_engine::Error::port("script output reference invalid", source)
                    })?;
            let capture = ToolCapture {
                state: if capped {
                    event_records::CaptureState::Capped
                } else {
                    event_records::CaptureState::Complete
                },
                retained_start: 0,
                retained_bytes: published.size(),
                total_bytes: Some(total),
                loss: capped.then_some(event_records::CaptureLoss::Limit),
                inline: None,
            };
            let manifest = match manifest {
                Some(bytes) => Some(self.stage_blob("application/json", bytes).await?),
                None => None,
            };
            let seen = self.files.seen().unsaved();
            let seen = seen.map_err(|source| turn_engine::Error::port("seen files", source))?;
            let seen_files = match seen {
                Some(seen) => {
                    let bytes = seen.encode().map_err(|source| {
                        turn_engine::Error::port("seen files encoding failed", source)
                    })?;
                    SeenFilesUpdate::Stored(self.stage_blob(SEEN_FILES_MEDIA_TYPE, bytes).await?)
                }
                None => SeenFilesUpdate::Unchanged,
            };
            Ok(ScriptSeal {
                capture: Some(capture),
                output: Some(output),
                manifest,
                seen_files,
            })
        })
    }
}
