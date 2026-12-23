//! [`Endpoint`]: the listener and its owned connection tasks (S3-1 §5.1, §5.3).
use crate::prelude::*;

use std::{fmt, sync::Arc, time::Instant};

use master_runtime::MasterRuntime;
use observe_base::tracing::{debug, info, warn};
use runtime_base::CancellationToken;
use tokio::task::{JoinHandle, JoinSet};

use base::BoxFuture;

use crate::{
    Accepted, BlobReader, BlobUploads, EndpointConfig, RawListener,
    admission::{Admission, DeviceConnections},
    conn::{self, Shared},
    uploads::Uploads,
};

/// The running protocol server of one master.
///
/// # Task tree
///
/// One accept task owns every connection task and the staged-upload sweeps; each
/// connection owns its writer, request workers and subscription pumps. Nothing is detached. [`Self::shutdown`] stops accepting,
/// sends `Goodbye{shutdown}` on every connection, drains writers within the configured
/// drain deadline and joins everything; dropping the endpoint aborts the accept task.
pub struct Endpoint {
    connections: DeviceConnections,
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
        // Ends the upload sweeper too, which holds the runtime.
        self.token.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Endpoint {
    /// Starts accepting connections from `listener`. `blobs` serves `ReadBlob`; `uploads`
    /// stages `PutBlob*`, swept for idle uploads every `upload_sweep_period`.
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
        uploads: Arc<dyn BlobUploads>,
        config: EndpointConfig,
    ) -> Result<Self, Error> {
        let handle = tokio::runtime::Handle::try_current().map_err(|source| {
            master_endpoint_err!(Internal, "no tokio runtime is running", source)
        })?;
        let parts = config.parts();
        let capacities = runtime.capacities();
        let admission = Arc::new(Admission::new(
            parts.max_unpaired,
            parts.pairing_attempts,
            parts.pairing_window,
            parts.max_connections_per_device,
        ));
        let connections = DeviceConnections(Arc::clone(&admission));
        let uploads = Uploads::new(
            uploads,
            parts.max_staged_uploads,
            parts.max_staged_per_device,
            parts.upload_ttl,
        );
        let shared = Arc::new(Shared {
            master_id: runtime.master_id(),
            capacities,
            runtime,
            config,
            blobs,
            uploads,
            admission,
        });
        let token = CancellationToken::new();
        let task = handle.spawn(accept(shared, listener, token.clone()));
        Ok(Self {
            connections,
            token,
            task: Some(task),
        })
    }

    /// The live device connections, for [`AdminSocket::start`](crate::AdminSocket::start).
    /// The handle holds no runtime; after shutdown it closes nothing.
    pub fn connections(&self) -> DeviceConnections {
        self.connections.clone()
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

/// What woke the accept loop.
enum Event {
    Joined(Result<(), tokio::task::JoinError>),
    Accepted(Result<Accepted, Error>),
}

async fn accept(shared: Arc<Shared>, listener: Box<dyn RawListener>, token: CancellationToken) {
    let parts = shared.config.parts().clone();
    let cap = parts.max_connections;
    let mut connections = JoinSet::new();
    // Its own task, so that its ticks never wake the accept loop.
    let sweeper = tokio::spawn(sweep(
        Arc::clone(&shared),
        token.clone(),
        parts.upload_sweep_period,
    ));
    // Kept across iterations: dropping an accept would cut a WebSocket handshake short.
    let mut pending: Option<BoxFuture<'_, Result<Accepted, Error>>> = None;
    loop {
        if pending.is_none() && connections.len() < cap {
            pending = Some(listener.accept());
        }
        let event = tokio::select! {
            biased;
            () = token.cancelled() => break,
            Some(joined) = connections.join_next(), if !connections.is_empty() => {
                Event::Joined(joined)
            }
            accepted = async {
                match pending.as_mut() {
                    Some(accepting) => accepting.await,
                    None => std::future::pending().await,
                }
            } => Event::Accepted(accepted),
        };
        match event {
            Event::Joined(Ok(())) => {}
            Event::Joined(Err(error)) => warn!(error = %error, "connection task failed"),
            Event::Accepted(accepted) => {
                pending = None;
                match accepted {
                    Ok(accepted) => {
                        connections.spawn(conn::serve(
                            Arc::clone(&shared),
                            accepted,
                            token.child(),
                        ));
                    }
                    Err(error) => {
                        debug!(error = %error, "accept failed");
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }
    drop(pending);
    drop(listener);
    if let Err(error) = sweeper.await {
        warn!(error = %error, "upload sweeper failed");
    }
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

/// Expires idle staged uploads every `period` until `token` is cancelled.
async fn sweep(shared: Arc<Shared>, token: CancellationToken, period: std::time::Duration) {
    let mut ticks = tokio::time::interval(period);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first tick is immediate; staging is also expired on each begin.
    ticks.tick().await;
    loop {
        tokio::select! {
            biased;
            () = token.cancelled() => break,
            _ = ticks.tick() => {
                tokio::select! {
                    biased;
                    () = token.cancelled() => break,
                    () = shared.uploads.sweep() => {}
                }
            }
        }
    }
}
