//! [`Endpoint`]: the listener and its owned connection tasks (S3-1 §5.1, §5.3).
use crate::prelude::*;

use std::{fmt, sync::Arc, time::Instant};

use master_runtime::MasterRuntime;
use observe_base::tracing::{debug, info, warn};
use runtime_base::CancellationToken;
use tokio::task::{JoinHandle, JoinSet};

use crate::{
    BlobReader, EndpointConfig, RawListener,
    admission::Admission,
    conn::{self, Shared},
};

/// The running protocol server of one master.
///
/// # Task tree
///
/// One accept task owns every connection task; each connection owns its writer, request
/// workers and subscription pumps. Nothing is detached. [`Self::shutdown`] stops accepting,
/// sends `Goodbye{shutdown}` on every connection, drains writers within the configured
/// drain deadline and joins everything; dropping the endpoint aborts the accept task.
pub struct Endpoint {
    token: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Endpoint")
            .field("stopping", &self.token.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Endpoint {
    /// Starts accepting connections from `listener`.
    ///
    /// The endpoint holds clones of `runtime` until [`Self::shutdown`] returns, so the caller
    /// can unwrap its `Arc` afterwards and shut the runtime down.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Internal`] when no Tokio runtime is running. Nothing is started.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn start(
        runtime: Arc<MasterRuntime>,
        listener: Box<dyn RawListener>,
        blobs: Arc<dyn BlobReader>,
        config: EndpointConfig,
    ) -> Result<Self, Error> {
        let handle = tokio::runtime::Handle::try_current().map_err(|source| {
            master_endpoint_err!(Internal, "no tokio runtime is running", source)
        })?;
        let parts = config.parts();
        let capacities = runtime.capacities();
        let admission = Admission::new(
            parts.max_unpaired,
            parts.pairing_attempts,
            parts.pairing_window,
            parts.max_connections_per_device,
        );
        let shared = Arc::new(Shared {
            master_id: runtime.master_id(),
            capacities,
            runtime,
            config,
            blobs,
            admission,
        });
        let token = CancellationToken::new();
        let task = handle.spawn(accept(shared, listener, token.clone()));
        Ok(Self {
            token,
            task: Some(task),
        })
    }

    /// Stops accepting, says `Goodbye{shutdown}` to every connection, drains and joins.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Timeout`] when tasks were still running at `deadline`; they are aborted
    /// and joined anyway, so no task outlives the call.
    ///
    /// # Cancellation
    ///
    /// Dropping the future aborts the remaining tasks.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn shutdown(mut self, deadline: Instant) -> Result<(), Error> {
        self.token.cancel();
        let Some(mut task) = self.task.take() else {
            return Ok(());
        };
        let deadline = tokio::time::Instant::from_std(deadline);
        if tokio::time::timeout_at(deadline, &mut task).await.is_ok() {
            info!("endpoint stopped");
            return Ok(());
        }
        task.abort();
        if let Err(error) = task.await {
            debug!(error = %error, "accept task aborted");
        }
        Err(master_endpoint_err!(
            Timeout,
            "endpoint did not stop in time"
        ))
    }
}

async fn accept(shared: Arc<Shared>, listener: Box<dyn RawListener>, token: CancellationToken) {
    let parts = shared.config.parts().clone();
    let cap = parts.max_connections;
    let mut connections = JoinSet::new();
    loop {
        let full = connections.len() >= cap;
        tokio::select! {
            biased;
            () = token.cancelled() => break,
            Some(joined) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = joined {
                    warn!(error = %error, "connection task failed");
                }
            }
            accepted = listener.accept(), if !full => match accepted {
                Ok(accepted) => {
                    connections.spawn(conn::serve(Arc::clone(&shared), accepted, token.child()));
                }
                Err(error) => {
                    debug!(error = %error, "accept failed");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            },
        }
    }
    drop(listener);
    // Connections saw the cancellation; give each its drain deadline, then abort.
    let drain = parts.drain_deadline.saturating_add(parts.write_deadline);
    let joined = tokio::time::timeout(drain, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if joined.is_err() {
        connections.shutdown().await;
    }
}
