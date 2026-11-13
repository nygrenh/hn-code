use crate::prelude::*;
use std::{net::SocketAddr, sync::Arc, time::Instant};

use crate::support::websocket_config;
use runtime_base::tokio::net::TcpListener;
use runtime_base::tokio::sync::Semaphore;
use runtime_base::tokio::time::{Instant as TokioInstant, timeout_at};
use tokio_tungstenite::accept_async_with_config;

/// Default cap on concurrent connections and in-progress handshakes.
pub const DEFAULT_MAX_CONNECTIONS: usize = 64;

/// A raw WebSocket listener with a validated message limit and a cap on
/// concurrent connections and handshakes.
pub struct ServerTransport {
    listener: TcpListener,
    config: TransportConfig,
    max_connections: usize,
    connections: Arc<Semaphore>,
}

impl std::fmt::Debug for ServerTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerTransport")
            .field("config", &self.config)
            .field("max_connections", &self.max_connections)
            .finish_non_exhaustive()
    }
}

impl ServerTransport {
    /// Binds with the default message limit and [`DEFAULT_MAX_CONNECTIONS`].
    ///
    /// # Errors
    ///
    /// Returns `Bind` if the address cannot be bound; no listener is created.
    ///
    /// # Deadline and cancellation
    ///
    /// Binding is a local operation without a deadline. Cancellation drops
    /// the attempt and returns no listener.
    pub async fn bind(address: &str) -> Result<Self, Error> {
        Self::bind_with_limits(address, TransportConfig::default(), DEFAULT_MAX_CONNECTIONS).await
    }

    /// Binds with a validated message limit and a connection cap.
    ///
    /// # Errors
    ///
    /// Returns `Accept` when `max_connections` is zero or exceeds Tokio's
    /// semaphore capacity and `Bind` if the address cannot be bound; no listener
    /// is created for either error.
    ///
    /// # Deadline and cancellation
    ///
    /// Binding is a local operation without a deadline. Cancellation drops
    /// the attempt and returns no listener.
    pub async fn bind_with_limits(
        address: &str,
        config: TransportConfig,
        max_connections: usize,
    ) -> Result<Self, Error> {
        if max_connections == 0 {
            return Err(transport_server_err!(
                Accept,
                "connection limit must be positive",
            ));
        }
        if max_connections > Semaphore::MAX_PERMITS {
            return Err(transport_server_err!(
                Accept,
                "connection limit exceeds transport capacity",
            ));
        }
        let listener = TcpListener::bind(address).await.map_err(|error| {
            transport_server_err!(Bind, "failed to bind WebSocket server", error,)
        })?;
        Ok(Self {
            listener,
            config,
            max_connections,
            connections: Arc::new(Semaphore::new(max_connections)),
        })
    }

    /// Returns the local listener address.
    ///
    /// # Errors
    ///
    /// Returns `Bind` if the operating system cannot report the address.
    pub fn local_addr(&self) -> Result<SocketAddr, Error> {
        self.listener
            .local_addr()
            .map_err(|error| transport_server_err!(Bind, "failed to read server address", error,))
    }

    /// Returns the validated configuration used for new connections.
    pub fn config(&self) -> TransportConfig {
        self.config
    }

    /// Returns the connection cap.
    pub fn max_connections(&self) -> usize {
        self.max_connections
    }

    /// Returns how many more connections may be accepted right now.
    pub fn available_connections(&self) -> usize {
        self.connections.available_permits()
    }

    /// Accepts and handshakes one connection before `deadline`.
    ///
    /// At the cap this waits for a permit (a connection dropping) before
    /// touching the socket, so excess peers queue in the kernel backlog and
    /// consume no handshake state. The permit lives until both halves of the
    /// returned connection are dropped.
    ///
    /// # Errors
    ///
    /// Returns `Accept` for a TCP or WebSocket handshake failure (the
    /// listener stays usable) and `Timeout` when `deadline` expires.
    ///
    /// # Cancellation
    ///
    /// Timeout, failure and cancellation drop only the in-progress attempt:
    /// no connection is returned, the permit is released, the listener
    /// remains usable and no task is detached.
    pub async fn accept_until(&self, deadline: Instant) -> Result<ServerConnection, Error> {
        match timeout_at(TokioInstant::from_std(deadline), self.accept_inner()).await {
            Ok(result) => result,
            Err(_) => Err(transport_server_err!(
                Timeout,
                "transport accept deadline expired",
            )),
        }
    }

    async fn accept_inner(&self) -> Result<ServerConnection, Error> {
        let permit = Arc::clone(&self.connections)
            .acquire_owned()
            .await
            .map_err(|error| {
                transport_server_err!(Accept, "connection semaphore unexpectedly closed", error,)
            })?;
        let (stream, _) = self.listener.accept().await.map_err(|error| {
            transport_server_err!(Accept, "failed to accept TCP connection", error,)
        })?;
        let socket = accept_async_with_config(stream, Some(websocket_config(self.config)))
            .await
            .map_err(|error| transport_server_err!(Accept, "WebSocket handshake failed", error,))?;
        Ok(ServerConnection::new(socket, self.config, permit))
    }
}
