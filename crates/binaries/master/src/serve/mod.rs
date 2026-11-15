//! `tau-master serve`: run until SIGINT or SIGTERM, then drain the endpoint and the
//! runtime in that order (S3-1 §5.3).
use crate::prelude::*;

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use master_endpoint::{
    AdminSocket, Endpoint, EndpointConfig, EndpointConfigParts, StoreBlobReader, StoreUploads,
    WsListener, re_exports::ServerTransport,
};
use master_runtime::MasterRuntime;
use observe_base::tracing::{info, warn};
use tokio::signal::unix::{Signal, SignalKind, signal};

use crate::{
    compose::{self, Pool},
    config::Settings,
    providers,
};

/// Binding the listener.
const BIND_DEADLINE: Duration = Duration::from_secs(10);
/// Endpoint shutdown: `Goodbye`, writer drain and join.
const ENDPOINT_STOP_DEADLINE: Duration = Duration::from_secs(5);
/// Admin socket shutdown.
const ADMIN_STOP_DEADLINE: Duration = Duration::from_secs(5);

/// Runs the master until a shutdown signal.
///
/// # Errors
///
/// Startup errors (`DataDirLocked`, `DataDir`, `Store`, `Config`, `Endpoint`,
/// `Runtime`, `Timeout`), or a shutdown that did not finish cleanly. Whatever started
/// is stopped before returning.
pub(crate) async fn serve(settings: Settings) -> Result<(), Error> {
    let pool = Pool::new();
    let result = run(&pool, &settings).await;
    pool.close().await;
    result
}

async fn run(pool: &Pool, settings: &Settings) -> Result<(), Error> {
    // Installed first, so a signal during startup still stops the master.
    let mut signals = Signals::install()?;
    let dir = compose::open_data_dir(pool, settings.data_dir()).await?;
    let root = dir.root().to_path_buf();
    let runtime = Arc::new(compose::start(pool, dir, settings).await?);
    let served = match Services::start(pool, settings, &root, &runtime).await {
        Ok(services) => {
            signals.wait().await;
            info!("shutting down");
            services.stop().await
        }
        Err(error) => Err(error),
    };
    let stopped = match Arc::try_unwrap(runtime) {
        Ok(runtime) => compose::stop(runtime, settings).await,
        Err(_shared) => Err(master_err!(
            Runtime,
            "master runtime still in use at shutdown"
        )),
    };
    served.and(stopped)?;
    info!("master stopped");
    Ok(())
}

/// The endpoint and the admin socket.
struct Services {
    endpoint: Endpoint,
    /// Absent when the data directory path is too long for a Unix socket.
    admin: Option<AdminSocket>,
}

impl Services {
    async fn start(
        pool: &Pool,
        settings: &Settings,
        root: &Path,
        runtime: &Arc<MasterRuntime>,
    ) -> Result<Self, Error> {
        let address = settings.listen().to_string();
        let transport = tokio::time::timeout(BIND_DEADLINE, ServerTransport::bind(&address))
            .await
            .map_err(|_elapsed| master_err!(Timeout, "listener did not bind in time"))?
            .map_err(|error| master_err!(Endpoint, "listener not bound", error))?;
        let bound = transport
            .local_addr()
            .map_err(|error| master_err!(Endpoint, "listener address unknown", error))?;
        let endpoints = settings.advertised(bound)?;
        let mut parts = EndpointConfigParts::new(settings.name().as_str(), endpoints.clone());
        parts.provider_kinds = providers::KINDS.map(String::from).to_vec();
        let config = EndpointConfig::try_new(parts)
            .map_err(|error| master_err!(Config, "endpoint configuration is invalid", error))?;
        let endpoint = Endpoint::start(
            Arc::clone(runtime),
            Box::new(WsListener::new(transport)),
            Arc::new(StoreBlobReader::new(root, compose::blob_store(pool))),
            Arc::new(StoreUploads::new(
                root,
                compose::upload_stage(pool),
                compose::upload_fault,
            )),
            config,
        )
        .map_err(|error| Error::endpoint(error, "endpoint not started"))?;
        let admin = match AdminSocket::start(root, Arc::clone(runtime), endpoints) {
            Ok(admin) => Some(admin),
            Err(error)
                if error.kind()
                    == (master_endpoint::ErrorKind::Invalid {
                        field: "admin_socket",
                    }) =>
            {
                warn!(error = %error, "admin socket disabled; `tau-master invite` needs a shorter data directory");
                None
            }
            Err(error) => {
                stop_endpoint(endpoint).await;
                return Err(Error::endpoint(error, "admin socket not started"));
            }
        };
        info!(address = %bound, admin = ?admin.as_ref().map(|admin| admin.path().display().to_string()), "master listening");
        Ok(Self { endpoint, admin })
    }

    /// Stops accepting and drains connections, then closes the admin socket.
    async fn stop(self) -> Result<(), Error> {
        let endpoint = self
            .endpoint
            .shutdown(Instant::now() + ENDPOINT_STOP_DEADLINE)
            .await
            .map_err(|error| Error::endpoint(error, "endpoint did not stop cleanly"));
        let Some(admin) = self.admin else {
            return endpoint;
        };
        let admin = tokio::time::timeout(ADMIN_STOP_DEADLINE, admin.shutdown())
            .await
            .map_err(|_elapsed| master_err!(Timeout, "admin socket did not stop in time"))
            .and_then(|stopped| {
                stopped.map_err(|error| Error::endpoint(error, "admin socket did not stop cleanly"))
            });
        endpoint.and(admin)
    }
}

async fn stop_endpoint(endpoint: Endpoint) {
    if let Err(error) = endpoint
        .shutdown(Instant::now() + ENDPOINT_STOP_DEADLINE)
        .await
    {
        warn!(error = %error, "endpoint did not stop cleanly");
    }
}

/// SIGINT and SIGTERM.
struct Signals {
    interrupt: Signal,
    terminate: Signal,
}

impl Signals {
    fn install() -> Result<Self, Error> {
        let install = |kind| {
            signal(kind)
                .map_err(|error| master_err!(Runtime, "signal handler not installed", error))
        };
        Ok(Self {
            interrupt: install(SignalKind::interrupt())?,
            terminate: install(SignalKind::terminate())?,
        })
    }

    async fn wait(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => info!("SIGINT received"),
            _ = self.terminate.recv() => info!("SIGTERM received"),
        }
    }
}
