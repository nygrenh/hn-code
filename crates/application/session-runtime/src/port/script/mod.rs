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
use runtime_base::TaskOwner;
use session::{
    SessionDb,
    re_exports::{BlobDigest, MediaType, ToolCallId, ToolCapture, TurnId},
};
use tokio::{
    sync::Notify,
    time::{Instant, timeout},
};
use turn_engine::{ScriptResources, ScriptSeal};

use crate::{SessionBlobs, SessionSpool, script_files::SessionFiles};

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
            let bytes = timeout(
                port.store_deadline,
                port.blobs.read_prefix(&blob, manifest::MAX_BYTES),
            )
            .await
            .map_err(|_elapsed| port_error("manifest read timed out"))?
            .map_err(|source| turn_engine::Error::port("manifest read failed", source))?
            .ok_or_else(|| port_error("manifest missing"))?;
            if bytes.len() as u64 != blob.size || BlobDigest::of(&bytes) != blob.digest {
                return Err(port_error("manifest integrity failure"));
            }
            state.store = manifest::Manifest::decode(&bytes)
                .map_err(|source| turn_engine::Error::port("invalid manifest", source))?;
        }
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
        let files = port.files.open(parent, Box::new(operations));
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
                Some(bytes) => {
                    let media = MediaType::new("application/json").map_err(|source| {
                        turn_engine::Error::port("manifest media type failed", source)
                    })?;
                    Some(
                        timeout(self.deadline, self.blobs.put(media, bytes))
                            .await
                            .map_err(|_elapsed| port_error("manifest write timed out"))?
                            .map_err(|source| {
                                turn_engine::Error::port("manifest write failed", source)
                            })?,
                    )
                }
                None => None,
            };
            Ok(ScriptSeal {
                capture: Some(capture),
                output: Some(output),
                manifest,
            })
        })
    }
}
