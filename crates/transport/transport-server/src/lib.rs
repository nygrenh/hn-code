//! Bounded raw WebSocket server transport.
//!
//! This layer owns TCP and WebSocket I/O only. Payloads are opaque bytes;
//! protocol encoding, synchronization, persistence, and secure-channel
//! policy belong to callers. The `*_until` methods accept caller-owned
//! deadlines for handshake and connection operations.
#![forbid(unsafe_code)]

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use runtime_base::tokio::net::{TcpListener, TcpStream};
use runtime_base::tokio::time::{Instant as TokioInstant, timeout_at};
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

pub use transport_base::{
    ConfigError, ConfigErrorKind, MAX_MESSAGE_SIZE, RawMessage, TransportConfig,
};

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
    ///
    /// # Deadline and cancellation
    ///
    /// This variant has no implicit deadline. Cancellation drops the
    /// in-progress bind and returns no listener.
    ///
    /// # Blocking
    ///
    /// Binding is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// A failed or cancelled bind owns no returned listener, task, or cleanup
    /// obligation.
    pub async fn bind(address: &str) -> Result<Self, Error> {
        Self::bind_with_config(address, TransportConfig::default()).await
    }

    /// Binds a listener with a validated transport configuration.
    ///
    /// # Errors
    ///
    /// Returns `ErrorKind::Bind` when the address cannot be bound. No listener
    /// is returned on error.
    ///
    /// # Deadline and cancellation
    ///
    /// This method has no implicit deadline. Cancellation drops the bind
    /// operation before a listener is returned.
    ///
    /// # Blocking
    ///
    /// Binding is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// No background work is detached; a cancelled or failed bind leaves no
    /// resource for the caller to drain.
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
    ///
    /// # Deadline and cancellation
    ///
    /// This variant has no implicit deadline. Cancellation drops the current
    /// accept or handshake attempt while leaving the listener usable.
    ///
    /// # Blocking
    ///
    /// Accept and handshake work is asynchronous and does not block an
    /// executor thread.
    ///
    /// # Cleanup
    ///
    /// A failed or cancelled attempt owns no returned connection and leaves
    /// no detached task; the listener remains owned by `self`.
    pub async fn accept(&self) -> Result<ServerConnection, Error> {
        self.accept_inner().await
    }

    /// Accepts and handshakes one connection before `deadline`.
    ///
    /// On timeout or cancellation the in-progress TCP/handshake attempt is
    /// dropped and the listener remains usable. A later call may retry with a
    /// fresh deadline.
    ///
    /// # Errors
    ///
    /// Returns `Accept` for a TCP or WebSocket failure and `Timeout` when the
    /// caller-owned deadline expires.
    ///
    /// # Blocking
    ///
    /// Accept and handshake work is asynchronous and does not block an
    /// executor thread.
    ///
    /// # Cleanup
    ///
    /// Timeout, failure, or cancellation drops only the in-progress attempt;
    /// the listener remains usable and no task is detached.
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
    ///
    /// # Errors
    ///
    /// Returns `MessageTooLarge` before any write for an oversized payload,
    /// or `Send` for an I/O failure. A failed write may have been partially
    /// delivered, so delivery is uncertain and the connection is terminal.
    ///
    /// # Deadline and cancellation
    ///
    /// This variant has no implicit deadline. Dropping the future cancels the
    /// write and makes the connection terminal.
    ///
    /// # Blocking
    ///
    /// The write is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// Terminal state is recorded by the connection guard; no task is
    /// detached and retry requires a new connection.
    pub async fn send(&mut self, payload: RawMessage) -> Result<(), Error> {
        self.send_inner(payload, None).await
    }

    /// Sends one payload before `deadline`. Timeout or cancellation is
    /// terminal because delivery may be uncertain.
    ///
    /// # Errors
    ///
    /// Returns `MessageTooLarge`, `Send`, or `Timeout`. Timeout, failure, or
    /// cancellation makes the connection terminal.
    ///
    /// # Blocking
    ///
    /// The write is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// The connection guard records terminal state and no detached write
    /// remains after this future completes or is cancelled.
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
    ///
    /// # Errors
    ///
    /// Returns `Receive` for a framing or I/O failure. A clean peer close is
    /// returned as `Ok(None)` and is terminal.
    ///
    /// # Deadline and cancellation
    ///
    /// This variant has no implicit deadline. Dropping the future cancels the
    /// receive and makes the connection terminal.
    ///
    /// # Blocking
    ///
    /// Receiving is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// EOF, failure, or cancellation is recorded by the connection guard; no
    /// receive task is detached.
    pub async fn recv(&mut self) -> Result<Option<RawMessage>, Error> {
        self.recv_inner(None).await
    }

    /// Receives the next payload before `deadline`. Timeout or cancellation is
    /// terminal; retry by creating a new connection.
    ///
    /// # Errors
    ///
    /// Returns `Receive`, `Timeout`, or `Ok(None)` for a clean peer close.
    ///
    /// # Blocking
    ///
    /// Receiving is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// Timeout, failure, or cancellation leaves the connection terminal and
    /// releases the receive future's owned I/O state.
    pub async fn recv_until(&mut self, deadline: Instant) -> Result<Option<RawMessage>, Error> {
        self.recv_inner(Some(deadline)).await
    }

    /// Performs a clean close without imposing a deadline. Close is
    /// idempotent after EOF, peer close, or an earlier failure.
    ///
    /// # Errors
    ///
    /// Returns `Close` for a WebSocket close failure. A close failure leaves
    /// the connection terminal.
    ///
    /// # Deadline and cancellation
    ///
    /// This variant has no implicit deadline. Dropping the future leaves the
    /// connection terminal rather than reporting an unconfirmed close.
    ///
    /// # Blocking
    ///
    /// Closing is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// Close owns its I/O through this future and detaches no cleanup task.
    pub async fn close(&mut self) -> Result<(), Error> {
        self.close_inner(None).await
    }

    /// Performs a clean close before `deadline`. Timeout, cancellation, or a
    /// close failure leaves this connection terminal.
    ///
    /// # Errors
    ///
    /// Returns `Close` for a WebSocket failure or `Timeout` when the
    /// caller-owned deadline expires.
    ///
    /// # Blocking
    ///
    /// Closing is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// Timeout, failure, or cancellation records terminal state and releases
    /// all close-operation resources without detaching work.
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
                self.socket.send(Message::Binary(payload.into_vec().into())),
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
            None => {
                self.socket
                    .send(Message::Binary(payload.into_vec().into()))
                    .await
            }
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
            let message =
                message.map_err(|error| receive_error(error, self.config.max_message_size()))?;
            match message {
                Message::Binary(payload) => {
                    terminal.complete();
                    return Ok(Some(RawMessage::from_vec(payload.to_vec())));
                }
                Message::Text(payload) => {
                    terminal.complete();
                    return Ok(Some(RawMessage::from_bytes(payload.as_bytes())));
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

    /// Splits this connection into independent read and write halves that
    /// can be driven concurrently: a caller can wait for the next client
    /// frame while separately pushing server-initiated messages, without one
    /// operation's cancellation affecting the other's in-flight state.
    ///
    /// The two halves share one terminal flag: a failure or clean close on
    /// either side marks the whole connection closed for both.
    ///
    /// # Blocking
    ///
    /// Splitting performs no I/O and does not block an executor thread.
    pub fn into_split(self) -> (ServerConnectionReader, ServerConnectionWriter) {
        let closed = Arc::new(AtomicBool::new(self.closed));
        let (sink, stream) = self.socket.split();
        (
            ServerConnectionReader {
                stream,
                config: self.config,
                closed: Arc::clone(&closed),
            },
            ServerConnectionWriter {
                sink,
                config: self.config,
                closed,
            },
        )
    }
}

/// The read half of a [`ServerConnection`] split by [`ServerConnection::into_split`].
pub struct ServerConnectionReader {
    stream: SplitStream<WebSocketStream<TcpStream>>,
    config: TransportConfig,
    closed: Arc<AtomicBool>,
}

impl fmt::Debug for ServerConnectionReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerConnectionReader")
            .field("config", &self.config)
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl ServerConnectionReader {
    /// Returns true after EOF, close, timeout, cancellation, or any I/O
    /// failure on either half. Terminal connections cannot be retried.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Receives the next payload before `deadline`. Timeout or cancellation is
    /// terminal for both halves; retry by creating a new connection.
    ///
    /// # Errors
    ///
    /// Returns `Receive`, `Timeout`, or `Ok(None)` for a clean peer close.
    ///
    /// # Deadline and cancellation
    ///
    /// Dropping this future cancels the receive and makes the connection
    /// terminal for both halves. A caller that races this future in a
    /// `select!` alongside other branches must pin it and reuse the same
    /// future across loop iterations rather than recreating it, so a
    /// sibling branch winning the race does not cancel an in-flight read.
    ///
    /// # Blocking
    ///
    /// Receiving is asynchronous and does not block an executor thread.
    pub async fn recv_until(&mut self, deadline: Instant) -> Result<Option<RawMessage>, Error> {
        ensure_open(&self.closed)?;
        let terminal = AtomicTerminalOnDrop::new(&self.closed);
        loop {
            let next = match timeout_at(TokioInstant::from_std(deadline), self.stream.next()).await
            {
                Ok(next) => next,
                Err(_) => {
                    return Err(transport_server_err!(
                        Timeout,
                        "transport receive deadline expired",
                    ));
                }
            };
            let Some(message) = next else {
                terminal.complete();
                self.closed.store(true, Ordering::SeqCst);
                return Ok(None);
            };
            let message =
                message.map_err(|error| receive_error(error, self.config.max_message_size()))?;
            match message {
                Message::Binary(payload) => {
                    terminal.complete();
                    return Ok(Some(RawMessage::from_vec(payload.to_vec())));
                }
                Message::Text(payload) => {
                    terminal.complete();
                    return Ok(Some(RawMessage::from_bytes(payload.as_bytes())));
                }
                Message::Close(_) => {
                    terminal.complete();
                    self.closed.store(true, Ordering::SeqCst);
                    return Ok(None);
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }
}

/// The write half of a [`ServerConnection`] split by [`ServerConnection::into_split`].
pub struct ServerConnectionWriter {
    sink: SplitSink<WebSocketStream<TcpStream>, Message>,
    config: TransportConfig,
    closed: Arc<AtomicBool>,
}

impl fmt::Debug for ServerConnectionWriter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerConnectionWriter")
            .field("config", &self.config)
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl ServerConnectionWriter {
    /// Returns true after EOF, close, timeout, cancellation, or any I/O
    /// failure on either half. Terminal connections cannot be retried.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Sends one payload before `deadline`. Timeout or cancellation is
    /// terminal for both halves because delivery may be uncertain.
    ///
    /// # Errors
    ///
    /// Returns `MessageTooLarge`, `Send`, or `Timeout`.
    ///
    /// # Blocking
    ///
    /// The write is asynchronous and does not block an executor thread.
    pub async fn send_until(
        &mut self,
        payload: RawMessage,
        deadline: Instant,
    ) -> Result<(), Error> {
        ensure_open(&self.closed)?;
        if payload.len() > self.config.max_message_size() {
            return Err(transport_server_err!(
                MessageTooLarge {
                    size: payload.len(),
                    max: self.config.max_message_size()
                },
                "transport message exceeds the configured limit",
            ));
        }
        let terminal = AtomicTerminalOnDrop::new(&self.closed);
        match timeout_at(
            TokioInstant::from_std(deadline),
            self.sink.send(Message::Binary(payload.into_vec().into())),
        )
        .await
        {
            Ok(result) => {
                result.map_err(|error| {
                    transport_server_err!(Send, "WebSocket send failed", error,)
                })?;
            }
            Err(_) => {
                return Err(transport_server_err!(
                    Timeout,
                    "transport send deadline expired",
                ));
            }
        }
        terminal.complete();
        Ok(())
    }

    /// Performs a clean close before `deadline`. Idempotent after EOF, peer
    /// close, or an earlier failure on either half.
    ///
    /// # Errors
    ///
    /// Returns `Close` for a WebSocket failure or `Timeout` when the
    /// caller-owned deadline expires.
    ///
    /// # Blocking
    ///
    /// Closing is asynchronous and does not block an executor thread.
    pub async fn close_until(&mut self, deadline: Instant) -> Result<(), Error> {
        if self.is_closed() {
            return Ok(());
        }
        let terminal = AtomicTerminalOnDrop::new(&self.closed);
        match timeout_at(TokioInstant::from_std(deadline), self.sink.close()).await {
            Ok(result) => {
                result.map_err(|error| {
                    transport_server_err!(Close, "WebSocket close failed", error,)
                })?;
            }
            Err(_) => {
                return Err(transport_server_err!(
                    Timeout,
                    "transport close deadline expired",
                ));
            }
        }
        terminal.complete();
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn ensure_open(closed: &AtomicBool) -> Result<(), Error> {
    if closed.load(Ordering::SeqCst) {
        return Err(transport_server_err!(Closed, "transport is closed"));
    }
    Ok(())
}

fn websocket_config(config: TransportConfig) -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(config.max_message_size()))
        .max_frame_size(Some(config.max_message_size()))
}

fn receive_error(error: WebSocketError, configured_max: usize) -> Error {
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
                max: max_size.min(configured_max),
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

/// Marks a split half's shared flag terminal if dropped before `complete`,
/// mirroring [`TerminalOnDrop`] for the `Arc<AtomicBool>` closed state shared
/// between a [`ServerConnectionReader`] and [`ServerConnectionWriter`].
struct AtomicTerminalOnDrop<'a> {
    closed: &'a AtomicBool,
    completed: bool,
}

impl<'a> AtomicTerminalOnDrop<'a> {
    fn new(closed: &'a AtomicBool) -> Self {
        Self {
            closed,
            completed: false,
        }
    }

    fn complete(mut self) {
        self.completed = true;
    }
}

impl Drop for AtomicTerminalOnDrop<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.closed.store(true, Ordering::SeqCst);
        }
    }
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::{
        MAX_MESSAGE_SIZE, ServerConnection, ServerConnectionReader, ServerConnectionWriter,
        ServerTransport, TransportConfig,
    };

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
        assert_send_sync::<ServerConnectionReader>();
        assert_send_sync::<ServerConnectionWriter>();
        assert_send_sync::<super::Error>();
    }
}
