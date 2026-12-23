//! `hn-code-master serve`: run until SIGINT or SIGTERM (Ctrl-C, close or shutdown on Windows),
//! then drain the endpoint, the
//! runtime and the process reaper in that order (S3-1 §5.3). A master whose data directory
//! was moved, deleted or replaced drains nothing: that would write to paths it lost.
use crate::prelude::*;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use master_endpoint::{
    AdminSocket, Endpoint, StoreBlobReader, StoreUploads, WsListener, re_exports::ServerTransport,
};
use master_runtime::{DataDir, MasterRuntime};
use observe_base::tracing::{info, warn};

use crate::{
    compose::{self, Pool, Reaper},
    config::Settings,
    providers,
};

/// Binding the listener.
const BIND_DEADLINE: Duration = Duration::from_secs(10);
/// Endpoint shutdown beyond its configured drain deadline: `Goodbye` and the join.
const ENDPOINT_STOP_MARGIN: Duration = Duration::from_secs(3);
/// Admin socket shutdown.
const ADMIN_STOP_DEADLINE: Duration = Duration::from_secs(5);

/// Runs the master until a shutdown signal.
///
/// # Errors
///
/// Startup errors (`DataDirLocked`, `DataDir`, `Store`, `Config`, `Endpoint`,
/// `Runtime`, `Timeout`), `DataDirLost`, or a shutdown that did not finish cleanly.
/// Whatever started is stopped before returning.
pub(crate) async fn serve(settings: Settings) -> Result<(), Error> {
    info!(pid = std::process::id(), "master starting");
    let pool = Pool::new();
    let result = supervised(&pool, &settings).await;
    pool.close().await;
    result?;
    info!("master stopped");
    Ok(())
}

/// Runs the master over a process reaper that outlives every actor.
async fn supervised(pool: &Pool, settings: &Settings) -> Result<(), Error> {
    let mut reaper = Reaper::start()?;
    let served = run(pool, settings, &mut reaper).await;
    served.and(reaper.stop().await)
}

async fn run(pool: &Pool, settings: &Settings, reaper: &mut Reaper) -> Result<(), Error> {
    // Installed first, so a signal during startup still stops the master.
    let mut signals = Signals::install()?;
    crate::control::check_admin_path(settings.data_dir()).await?;
    let first_start = !settings.data_dir().join("master.db").exists();
    let dir = compose::open_data_dir(pool, settings.data_dir()).await?;
    crate::control::clear_stop_request(dir.root());
    crate::control::clear_listen(&dir);
    tokio::select! {
        biased;
        // Dropping the other branch aborts every task, as a crash would.
        lost = crate::control::directory_lost(&dir) => Err(lost),
        served = run_in(pool, settings, &dir, first_start, &mut signals, reaper) => served,
    }
}

/// Runs the master in the locked `dir`, from the runtime's start to its orderly stop.
async fn run_in(
    pool: &Pool,
    settings: &Settings,
    dir: &DataDir,
    first_start: bool,
    signals: &mut Signals,
    reaper: &mut Reaper,
) -> Result<(), Error> {
    let runtime = compose::start(pool, dir.clone(), settings, reaper.handle()).await?;
    let runtime = Arc::new(runtime);
    let served = match Services::start(pool, settings, dir, &runtime, first_start).await {
        Ok(services) => {
            let ended = tokio::select! {
                () = signals.wait() => Ok(()),
                () = crate::control::stop_requested(dir) => {
                    info!("stop requested");
                    Ok(())
                }
                failed = reaper.failed() => Err(failed),
            };
            info!("shutting down");
            crate::control::clear_listen(dir);
            ended.and(services.stop().await)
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
    served.and(stopped)
}

/// The endpoint and the admin socket.
struct Services {
    endpoint: Endpoint,
    /// The configured drain deadline plus [`ENDPOINT_STOP_MARGIN`].
    stop_deadline: Duration,
    admin: AdminSocket,
}

impl Services {
    async fn start(
        pool: &Pool,
        settings: &Settings,
        dir: &DataDir,
        runtime: &Arc<MasterRuntime>,
        first_start: bool,
    ) -> Result<Self, Error> {
        let root = dir.root();
        let address = settings.listen().to_string();
        let transport = tokio::time::timeout(BIND_DEADLINE, ServerTransport::bind(&address))
            .await
            .map_err(|_elapsed| master_err!(Timeout, "listener did not bind in time"))?
            .map_err(|error| {
                master_err!(
                    Endpoint,
                    format!(
                        "cannot listen on {address}; is the port in use? \
                         change `listen` in master.toml or pass --listen"
                    ),
                    error
                )
            })?;
        let bound = transport
            .local_addr()
            .map_err(|error| master_err!(Endpoint, "listener address unknown", error))?;
        let endpoints = settings.advertised(bound)?;
        let config = settings.endpoint(endpoints.clone(), providers::KINDS.to_vec())?;
        let stop_deadline = config.parts().drain_deadline + ENDPOINT_STOP_MARGIN;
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
        let admin = match AdminSocket::start(
            root,
            Arc::clone(runtime),
            endpoint.connections(),
            endpoints,
        ) {
            Ok(admin) => admin,
            Err(error)
                if error.kind()
                    == (master_endpoint::ErrorKind::Invalid {
                        field: "admin_socket",
                    }) =>
            {
                stop_endpoint(endpoint, stop_deadline).await;
                return Err(master_err!(
                    Config,
                    "the data directory path is too long for the master's admin socket; use a shorter one",
                    error
                ));
            }
            Err(error) => {
                stop_endpoint(endpoint, stop_deadline).await;
                return Err(Error::endpoint(error, "admin socket not started"));
            }
        };
        crate::control::write_listen(dir, bound);
        eprintln!(
            "hn-code-master listening on ws://{bound} (data: {})",
            root.display()
        );
        if first_start {
            eprintln!(
                "to pair a client: run `hn-code-master invite`, then `hn-code masters add <link>`; or run `hn-code setup`"
            );
        }
        info!(address = %bound, admin = %admin.path().display(), "master listening");
        Ok(Self {
            endpoint,
            stop_deadline,
            admin,
        })
    }

    /// Stops accepting and drains connections, then closes the admin socket.
    async fn stop(self) -> Result<(), Error> {
        let endpoint = self
            .endpoint
            .shutdown(Instant::now() + self.stop_deadline)
            .await
            .map_err(|error| Error::endpoint(error, "endpoint did not stop cleanly"));
        let admin = tokio::time::timeout(ADMIN_STOP_DEADLINE, self.admin.shutdown())
            .await
            .map_err(|_elapsed| master_err!(Timeout, "admin socket did not stop in time"))
            .and_then(|stopped| {
                stopped.map_err(|error| Error::endpoint(error, "admin socket did not stop cleanly"))
            });
        endpoint.and(admin)
    }
}

async fn stop_endpoint(endpoint: Endpoint, deadline: Duration) {
    if let Err(error) = endpoint.shutdown(Instant::now() + deadline).await {
        warn!(error = %error, "endpoint did not stop cleanly");
    }
}

/// SIGINT and SIGTERM.
#[cfg(unix)]
pub(crate) struct Signals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Signals {
    pub(crate) fn install() -> Result<Self, Error> {
        use tokio::signal::unix::{SignalKind, signal};
        let install = |kind| {
            signal(kind)
                .map_err(|error| master_err!(Runtime, "signal handler not installed", error))
        };
        Ok(Self {
            interrupt: install(SignalKind::interrupt())?,
            terminate: install(SignalKind::terminate())?,
        })
    }

    pub(crate) async fn wait(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => info!("SIGINT received"),
            _ = self.terminate.recv() => info!("SIGTERM received"),
        }
    }
}

/// Ctrl-C, console close and system shutdown.
#[cfg(windows)]
pub(crate) struct Signals {
    interrupt: tokio::signal::windows::CtrlC,
    close: tokio::signal::windows::CtrlClose,
    shutdown: tokio::signal::windows::CtrlShutdown,
}

#[cfg(windows)]
impl Signals {
    pub(crate) fn install() -> Result<Self, Error> {
        use tokio::signal::windows::{ctrl_c, ctrl_close, ctrl_shutdown};
        let failed = |error| master_err!(Runtime, "console handler not installed", error);
        Ok(Self {
            interrupt: ctrl_c().map_err(failed)?,
            close: ctrl_close().map_err(failed)?,
            shutdown: ctrl_shutdown().map_err(failed)?,
        })
    }

    pub(crate) async fn wait(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => info!("Ctrl-C received"),
            _ = self.close.recv() => info!("console close received"),
            _ = self.shutdown.recv() => info!("system shutdown received"),
        }
    }
}
