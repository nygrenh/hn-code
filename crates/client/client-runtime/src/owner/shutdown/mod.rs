//! Graceful stop: Goodbye to every master, then drain and join.
use crate::prelude::*;

use std::time::Instant;

use client_state::Input;
use client_state::view::Intent;
use id_base::MasterId;

use super::Owner;

impl Owner {
    /// Asks every master to disconnect, waits for the tasks until `deadline`,
    /// then aborts the rest and closes the blocking pool.
    pub(super) async fn finish(&mut self, deadline: Instant) -> Result<(), Error> {
        let masters: Vec<MasterId> = self.state.masters().collect();
        for master in masters {
            let id = self.intents.next();
            self.apply(Input::Intent(id, Intent::Disconnect(master)));
        }
        self.live.clear();
        self.wake = None;
        self.heartbeat = None;
        // The worker drains what is queued, then ends.
        self.store = None;
        let mut failed = 0_usize;
        let until = tokio::time::Instant::from_std(deadline);
        while !self.tasks.is_empty() {
            tokio::select! {
                joined = self.tasks.join_next() => match joined {
                    Some(Err(_)) => failed = failed.saturating_add(1),
                    Some(Ok(_)) => {}
                    None => break,
                },
                // Tasks may wait to report; their reports no longer matter.
                Some(_late) = self.inputs.recv() => {}
                () = tokio::time::sleep_until(until) => break,
            }
        }
        let report = self.tasks.shutdown(Instant::now()).await;
        let pool = self.pool.shutdown(deadline).await;
        if failed > 0 || !report.is_clean() || pool.is_err() {
            return Err(client_runtime_err!(
                ShutdownUnclean,
                "client runtime tasks did not stop cleanly"
            ));
        }
        Ok(())
    }
}
