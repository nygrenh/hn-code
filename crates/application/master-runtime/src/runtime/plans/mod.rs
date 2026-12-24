//! Answers to plans.
use crate::prelude::*;

use id_base::SessionId;
use session_runtime::{PlanResponded, RespondPlanRequest};

use super::MasterRuntime;

impl MasterRuntime {
    /// Accepts or rejects a plan; the first answer wins. Accepting also queues the work.
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown session, `SessionUnavailable`, `Busy`, and the actor's
    /// `Session` kinds: `NotFound{Plan}`, `PlanRefused` with the reason (nothing changes),
    /// `IdempotencyConflict`, `Archived`, `Busy`.
    ///
    /// # Cancellation
    ///
    /// Once routed, the answer is durable even if the caller stops waiting.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn respond_plan(
        &self,
        session_id: SessionId,
        request: RespondPlanRequest,
    ) -> Result<PlanResponded, Error> {
        self.available(session_id).await?;
        let actor = self.supervisor.activate(session_id).await?;
        actor
            .handle
            .respond_plan(request)
            .await
            .map_err(|source| Error::session(source, "plan not answered"))
    }
}
