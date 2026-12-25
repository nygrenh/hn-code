//! Summaries a running turn writes: their start, and their root or failure.
use crate::prelude::*;

use session::{TurnSummary, re_exports::TurnId};
use turn_engine::{SummaryError, SummaryStart, SummaryText};

use crate::actor::{SessionActor, now};

impl SessionActor {
    pub(super) async fn start_turn_summary(
        &mut self,
        turn: TurnId,
        start: SummaryStart,
    ) -> Result<(), Error> {
        let record = self.session.state().tree().turn(turn);
        let writer = start
            .writer
            .or_else(|| record.and_then(session::TurnRecord::choice));
        let summary = TurnSummary {
            summary: start.summary,
            refused: start.refused,
            writer: writer
                .ok_or_else(|| session_runtime_err!(Internal, "a running turn has a model"))?,
            choice: start.choice,
            prompt_version: start.prompt_version,
            tokens_before: start.tokens_before,
            at: now()?,
        };
        let planned = self
            .session
            .start_turn_summary(summary, &mut self.ids)
            .map_err(|source| Error::session(source, "summary start planning failed"))?;
        self.commit(planned).await.map(drop)
    }

    /// Records the root or the failure; the turn goes on either way.
    pub(super) async fn end_turn_summary(
        &mut self,
        result: Result<SummaryText, SummaryError>,
        latency_ms: u64,
    ) -> Result<(), Error> {
        let result = self.summary_result(result, latency_ms).await;
        let planned = self
            .session
            .finish_turn_summary(result, now()?, &mut self.ids)
            .map_err(|source| Error::session(source, "summary end planning failed"))?;
        self.commit(planned).await.map(drop)
    }
}
