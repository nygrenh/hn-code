//! Bounded raw WebSocket server transport.
//!
//! This layer owns TCP and WebSocket I/O only. Payloads are opaque bytes;
//! protocol encoding, synchronization, persistence, and secure-channel
//! policy belong to callers. The `*_until` methods accept caller-owned
//! deadlines for handshake and connection operations.
#![forbid(unsafe_code)]

use std::{fmt, time::Instant};

use futures_util::{SinkExt, StreamExt};
use runtime_base::tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant as TokioInstant, timeout_at};
use tokio_tungstenite::{
    WebSocketStream, accept_async_with_config,
    tungstenite::{
        Message, error::CapacityError, error::Error as WebSocketError, protocol::WebSocketConfig,
    },
};
error_base::define_error!(
    Error,
    ErrorKind,
    transport_server_err {
        Bind,
        Accept,
        Send,
        Receive,
        Close,
        Timeout,
        MessageTooLarge { size: usize, max: usize },
        Closed
    }
);

/// A raw WebSocket listener with a validated message limit.
pub struct ServerTransport {
    listener: TcpListener,
    config: TransportConfig,
}

impl fmt::Debug for ServerTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerTransport")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl ServerTransport {
    /// Binds a listener using the one-MiB default configuration.
    ///
    /// This operation has no implicit deadline. Use [`Self::bind`] only when
    /// the caller controls the surrounding task; accepting and handshaking
    /// have the explicit [`Self::accept_until`] deadline variant.
    ///
    /// # Errors
    ///
    /// Returns `ErrorKind::Bind` if the address cannot be bound.
    pub async fn bind(address: &str) -> Result<Self, Error> {
        Self::bind_with_config(address, TransportConfig::default()).await
    }

    /// Binds a listener with a validated transport configuration.
    pub async fn bind_with_config(address: &str, config: TransportConfig) -> Result<Self, Error> {
        let listener = TcpListener::bind(address).await.map_err(|error| {
            transport_server_err!(Bind, "failed to bind WebSocket server", error,)
        })?;
        Ok(Self { listener, config })
    }

    /// Returns the local listener address.
    ///
    /// # Errors
    ///
    /// Returns `ErrorKind::Bind` if the operating system cannot report the
    /// address.
    pub fn local_addr(&self) -> Result<std::net::SocketAddr, Error> {
        self.listener
            .local_addr()
            .map_err(|error| transport_server_err!(Bind, "failed to read server address", error,))
    }

    /// Returns the validated configuration used for new connections.
    pub fn config(&self) -> TransportConfig {
        self.config
    }

    /// Stops accepting new connections by dropping the listener.
    ///
    /// Existing [`ServerConnection`] values are unaffected. This is a local
    /// synchronous operation and does not close or drain active connections.
    pub fn shutdown(self) {}

    /// Accepts and handshakes one connection without imposing a deadline.
    ///
    /// `accept` waits for a TCP peer and then for its WebSocket handshake.
    /// A handshake or accept failure affects only that attempt; the listener
    /// remains usable for later connections.
    ///
    /// # Errors
    ///
    /// Returns `ErrorKind::Accept` for TCP or WebSocket handshake failures.
    pub async fn accept(&self) -> Result<ServerConnection, Error> {
        self.accept_inner().await
    }

    /// Accepts and handshakes one connection before `deadline`.
    ///
    /// On timeout or cancellation the in-progress TCP/handshake attempt is
    /// dropped and the listener remains usable. A later call may retry with a
    /// fresh deadline.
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
        let (stream, _) = self.listener.accept().await.map_err(|error| {
            transport_server_err!(Accept, "failed to accept TCP connection", error,)
        })?;
        let socket = accept_async_with_config(stream, Some(websocket_config(self.config)))
            .await
            .map_err(|error| transport_server_err!(Accept, "WebSocket handshake failed", error,))?;
        Ok(ServerConnection {
            socket,
            config: self.config,
            closed: false,
        })
    }
}

/// A raw WebSocket server connection. Payloads are opaque bytes and are not
/// encrypted; TLS is not provided by this listener, and secure-channel
/// wrapping must happen above this crate.
pub struct ServerConnection {
    socket: WebSocketStream<TcpStream>,
    config: TransportConfig,
    closed: bool,
}

impl fmt::Debug for ServerConnection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerConnection")
            .field("config", &self.config)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl ServerConnection {
    /// Returns false because this raw TCP listener does not terminate TLS.
    /// This says nothing about an application-layer secure channel.
    pub const fn is_tls(&self) -> bool {
        false
    }

    /// Returns true after EOF, close, timeout, cancellation, or any I/O
    /// failure. Terminal connections cannot be retried.
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Returns the validated message limit used by this connection.
    pub const fn config(&self) -> TransportConfig {
        self.config
    }

    /// Sends one payload without imposing a deadline.
    ///
    /// Oversized payloads are rejected before WebSocket message assembly and
    /// leave this connection open. A send failure is terminal.
    pub async fn send(&mut self, payload: RawMessage) -> Result<(), Error> {
        self.send_inner(payload, None).await
    }

    /// Sends one payload before `deadline`. Timeout or cancellation is
    /// terminal because delivery may be uncertain.
    pub async fn send_until(
        &mut self,
        payload: RawMessage,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.send_inner(payload, Some(deadline)).await
    }

    /// Receives the next binary or text payload without imposing a deadline.
    /// Ping and pong control frames are handled internally. `Ok(None)` is a
    /// terminal clean peer-close/EOF result.
    pub async fn recv(&mut self) -> Result<Option<RawMessage>, Error> {
        self.recv_inner(None).await
    }

    /// Receives the next payload before `deadline`. Timeout or cancellation is
    /// terminal; retry by creating a new connection.
    pub async fn recv_until(&mut self, deadline: Instant) -> Result<Option<RawMessage>, Error> {
        self.recv_inner(Some(deadline)).await
    }

    /// Performs a clean close without imposing a deadline. Close is
    /// idempotent after EOF, peer close, or an earlier failure.
    pub async fn close(&mut self) -> Result<(), Error> {
        self.close_inner(None).await
    }

    /// Performs a clean close before `deadline`. Timeout, cancellation, or a
    /// close failure leaves this connection terminal.
    pub async fn close_until(&mut self, deadline: Instant) -> Result<(), Error> {
        self.close_inner(Some(deadline)).await
    }

    async fn send_inner(
        &mut self,
        payload: RawMessage,
        deadline: Option<Instant>,
    ) -> Result<(), Error> {
        self.ensure_open()?;
        if payload.len() > self.config.max_message_size() {
            return Err(transport_server_err!(
                MessageTooLarge {
                    size: payload.len(),
                    max: self.config.max_message_size()
                },
                "transport message exceeds the configured limit",
            ));
        }

        let terminal = TerminalOnDrop::new(&mut self.closed);
        let result = match deadline {
            Some(deadline) => match timeout_at(
                TokioInstant::from_std(deadline),
                self.socket.send(Message::Binary(payload)),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => {
                    return Err(transport_server_err!(
                        Timeout,
                        "transport send deadline expired",
                    ));
                }
            },
            None => self.socket.send(Message::Binary(payload)).await,
        };
        result.map_err(|error| transport_server_err!(Send, "WebSocket send failed", error,))?;
        terminal.complete();
        Ok(())
    }

    async fn recv_inner(&mut self, deadline: Option<Instant>) -> Result<Option<RawMessage>, Error> {
        self.ensure_open()?;
        let terminal = TerminalOnDrop::new(&mut self.closed);
        loop {
            let next = match deadline {
                Some(deadline) => {
                    match timeout_at(TokioInstant::from_std(deadline), self.socket.next()).await {
                        Ok(next) => next,
                        Err(_) => {
                            return Err(transport_server_err!(
                                Timeout,
                                "transport receive deadline expired",
                            ));
                        }
                    }
                }
                None => self.socket.next().await,
            };
            let Some(message) = next else {
                terminal.complete();
                self.closed = true;
                return Ok(None);
            };
            let message = message.map_err(receive_error)?;
            match message {
                Message::Binary(payload) => {
                    terminal.complete();
                    return Ok(Some(payload));
                }
                Message::Text(payload) => {
                    terminal.complete();
                    return Ok(Some(RawMessage::copy_from_slice(payload.as_bytes())));
                }
                Message::Close(_) => {
                    terminal.complete();
                    self.closed = true;
                    return Ok(None);
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }

    async fn close_inner(&mut self, deadline: Option<Instant>) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        let terminal = TerminalOnDrop::new(&mut self.closed);
        let result = match deadline {
            Some(deadline) => {
                match timeout_at(TokioInstant::from_std(deadline), self.socket.close(None)).await {
                    Ok(result) => result,
                    Err(_) => {
                        return Err(transport_server_err!(
                            Timeout,
                            "transport close deadline expired",
                        ));
                    }
                }
            }
            None => self.socket.close(None).await,
        };
        result.map_err(|error| transport_server_err!(Close, "WebSocket close failed", error,))?;
        terminal.complete();
        self.closed = true;
        Ok(())
    }

    fn ensure_open(&self) -> Result<(), Error> {
        if self.closed {
            return Err(transport_server_err!(Closed, "transport is closed"));
        }
        Ok(())
    }
}

fn websocket_config(config: TransportConfig) -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(config.max_message_size()))
        .max_frame_size(Some(config.max_message_size()))
}

fn receive_error(error: WebSocketError) -> Error {
    let too_long = match &error {
        WebSocketError::Capacity(CapacityError::MessageTooLong { size, max_size }) => {
            Some((*size, *max_size))
        }
        _ => None,
    };
    match too_long {
        Some((size, max_size)) => transport_server_err!(
            MessageTooLarge {
                size,
                max: max_size.min(MAX_MESSAGE_SIZE),
            },
            "transport message exceeds the configured limit",
            error,
        ),
        None => transport_server_err!(Receive, "WebSocket receive failed", error,),
    }
}

struct TerminalOnDrop<'a> {
    closed: &'a mut bool,
    completed: bool,
}

impl<'a> TerminalOnDrop<'a> {
    fn new(closed: &'a mut bool) -> Self {
        Self {
            closed,
            completed: false,
        }
    }

    fn complete(mut self) {
        self.completed = true;
    }
}

impl Drop for TerminalOnDrop<'_> {
    fn drop(&mut self) {
        if !self.completed {
            *self.closed = true;
        }
    }
}

pub use transport_base::{
    ConfigError, ConfigErrorKind, MAX_MESSAGE_SIZE, RawMessage, TransportConfig,
};

pub mod prelude {
    pub use crate::{
        ConfigError, ConfigErrorKind, Error, ErrorKind, RawMessage, ServerConnection,
        ServerTransport, TransportConfig,
    };
}

pub mod re_exports {
    pub use crate::{ConfigError, ConfigErrorKind, MAX_MESSAGE_SIZE, RawMessage, TransportConfig};
}

#[cfg(test)]
mod tests {
    use super::{MAX_MESSAGE_SIZE, ServerConnection, ServerTransport, TransportConfig};

    #[test]
    fn server_default_is_bounded_to_one_mib() {
        assert_eq!(
            TransportConfig::default().max_message_size(),
            MAX_MESSAGE_SIZE
        );
    }

    #[test]
    fn public_transport_types_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<ServerTransport>();
        assert_send_sync::<ServerConnection>();
        assert_send_sync::<super::Error>();
    }
}
