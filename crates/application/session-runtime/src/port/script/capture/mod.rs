//! Spools printed text off the script's own steps.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use session::re_exports::ToolCallId;
use tokio::{sync::Notify, time::timeout};

use crate::SessionSpool;

use super::{super::port_error, State};

pub(super) struct CaptureWriter {
    pub(super) parent: ToolCallId,
    pub(super) state: Arc<Mutex<State>>,
    pub(super) ready: Arc<Notify>,
    pub(super) spool: Arc<dyn SessionSpool>,
    pub(super) live: Arc<crate::live::Live>,
    pub(super) deadline: Duration,
}

impl CaptureWriter {
    /// Appends printed text until the script is sealed.
    pub(super) async fn run(self) -> Result<(), turn_engine::Error> {
        let mut offset = 0_u64;
        loop {
            let (pending, sealed) = {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_poisoned| port_error("script capture state failed"))?;
                (std::mem::take(&mut state.printed), state.sealed)
            };
            for bytes in pending.chunks(agent::MAX_RANGE_BYTES as usize) {
                timeout(self.deadline, self.spool.append(bytes.to_vec()))
                    .await
                    .map_err(|_elapsed| port_error("script capture timed out"))?
                    .map_err(|source| turn_engine::Error::port("script capture failed", source))?;
                self.live.output_at(
                    self.parent.into(),
                    exec::OutputStream::Stdout,
                    offset,
                    bytes,
                );
                offset += bytes.len() as u64;
            }
            if sealed {
                return Ok(());
            }
            self.ready.notified().await;
        }
    }
}
