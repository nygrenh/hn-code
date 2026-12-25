//! How full the model's window is, for one-time reads.
use crate::prelude::*;

use std::sync::Arc;

use id_base::SessionId;
use observe_base::tracing::warn;
use session::SessionSummary;
use session_runtime::{ContextMeter, ContextMeterParts, ContextUsageView, ModelResolver};
use tokio::time::timeout;

use super::MasterRuntime;

impl MasterRuntime {
    /// Measures the session's next request without opening an actor. A failure is logged and
    /// leaves the value out, because the rest of the detail does not depend on it.
    pub(super) async fn context_of(
        &self,
        session_id: SessionId,
        summary: &SessionSummary,
    ) -> Option<ContextUsageView> {
        let measured = timeout(
            self.shared.deadline(),
            self.measure_context(session_id, summary),
        )
        .await;
        match measured {
            Ok(Ok(usage)) => usage,
            Ok(Err(error)) => {
                warn!(session = %session_id, error = %error, "context usage not measured");
                None
            }
            Err(_elapsed) => {
                warn!(session = %session_id, "context usage took too long");
                None
            }
        }
    }

    async fn measure_context(
        &self,
        session_id: SessionId,
        summary: &SessionSummary,
    ) -> Result<Option<ContextUsageView>, Error> {
        let failed = |source| Error::session(source, "context usage not measured");
        // A running turn has its own model, which only its actor knows.
        if let Some(handle) = self.supervisor.peek(session_id).await? {
            return handle.context_usage().await.map_err(failed);
        }
        let shared = &self.shared;
        let project_id = self.get_session(session_id).await?.parts().project_id;
        let meter = ContextMeter::new(ContextMeterParts {
            db: self.read_only(session_id).await?,
            models: Arc::clone(&self.models) as Arc<dyn ModelResolver>,
            blobs: shared
                .ports
                .blobs
                .open(&shared.dir.session_dir(session_id))?,
            tools: Arc::clone(&shared.ports.tools),
            folder: shared
                .project_folder(project_id)
                .await?
                .as_path()
                .to_path_buf(),
            deadline: shared.deadline(),
        });
        meter.measure_stored(summary).await.map_err(failed)
    }

    /// Has the open sessions measure again, and ask again if needed, after a profile changed.
    pub(super) fn profiles_changed(&self) {
        // The next request of a session resolves its profile anew anyway.
        if let Err(error) = self.supervisor.profiles_changed() {
            warn!(error = %error, "sessions not told of a changed profile");
        }
    }
}
