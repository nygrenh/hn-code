//! Bounded raw WebSocket client transport.
//!
//! This layer owns I/O and WebSocket framing only. Payloads are opaque bytes;
//! protocol encoding, synchronization, persistence, and secure-channel
//! policy belong to callers. Use the `*_until` methods when an operation must
//! have a caller-selected deadline.
#![forbid(unsafe_code)]

use std::{fmt, time::Instant};

use futures_util::{SinkExt, StreamExt};
use runtime_base::tokio::net::TcpStream;
use runtime_base::tokio::time::{Instant as TokioInstant, timeout_at};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

error_base::define_error!(
    Error,
    ErrorKind,
    transport_client_err {
        Connect,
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

/// A raw WebSocket client. Payloads are opaque bytes.
pub struct ClientTransport {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    config: TransportConfig,
    tls: bool,
    closed: bool,
}

impl fmt::Debug for ClientTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientTransport")
            .field("config", &self.config)
            .field("tls", &self.tls)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl ClientTransport {
    /// Connects with the default one-MiB message limit and no operation
    /// deadline.
    ///
    /// Prefer [`Self::connect_with_config_until`] for bounded startup.
    ///
    /// # Errors
    ///
    /// Returns `Connect` for URL, DNS, TCP, TLS, or handshake failures.
    /// Cancellation drops the in-progress connection and does not produce a
    /// reusable transport.
    ///
    /// # Deadline
    ///
    /// This variant has no implicit deadline; the caller must bound the
    /// returned future when connection establishment must complete.
    ///
    /// # Blocking
    ///
    /// DNS, TCP, TLS, and WebSocket work is asynchronous and does not block an
    /// executor thread.
    ///
    /// # Cleanup
    ///
    /// Cancellation or failure drops the in-progress socket. No task or
    /// connection is retained for later cleanup.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        Self::connect_with_config(url, TransportConfig::default()).await
    }

    /// Connects with a validated transport configuration and no deadline.
    ///
    /// # Errors
    ///
    /// Returns `Connect` for URL, DNS, TCP, TLS, or WebSocket handshake
    /// failures. The configuration is validated before connection state is
    /// returned.
    ///
    /// # Cancellation
    ///
    /// Cancellation drops the in-progress connection; no transport is
    /// returned and no partial connection can be reused.
    ///
    /// # Blocking
    ///
    /// Connection work is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// The dropped connection attempt owns all of its I/O and leaves no
    /// detached task or cleanup obligation.
    pub async fn connect_with_config(url: &str, config: TransportConfig) -> Result<Self, Error> {
        connect_inner(url, config, None).await
    }

    /// Connects with the default configuration before `deadline`.
    ///
    /// A timeout or cancellation means that no connection is returned; callers
    /// may start a fresh connection attempt using a new deadline.
    ///
    /// # Errors
    ///
    /// Returns `Connect` for connection or handshake failures and `Timeout`
    /// when the caller-owned deadline expires.
    ///
    /// # Blocking
    ///
    /// Connection work is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// A timeout or cancellation drops the in-progress connection attempt;
    /// no task or partially usable transport remains.
    pub async fn connect_until(url: &str, deadline: Instant) -> Result<Self, Error> {
        Self::connect_with_config_until(url, TransportConfig::default(), deadline).await
    }

    /// Connects with a validated configuration before `deadline`.
    ///
    /// # Errors
    ///
    /// Returns `Connect` for URL, DNS, TCP, TLS, or handshake failures and
    /// `Timeout` when `deadline` expires. No transport is returned on error.
    ///
    /// # Cancellation
    ///
    /// Cancellation drops the in-progress attempt and leaves no reusable
    /// connection or partial commit.
    ///
    /// # Blocking
    ///
    /// Connection work is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// The attempt is owned by this future and is dropped on cancellation or
    /// failure; no background task is detached.
    pub async fn connect_with_config_until(
        url: &str,
        config: TransportConfig,
        deadline: Instant,
    ) -> Result<Self, Error> {
        connect_inner(url, config, Some(deadline)).await
    }

    /// Returns true only when this client connected through a `wss://` TLS
    /// endpoint. This is not a protocol-authentication or authorization query.
    pub fn is_tls(&self) -> bool {
        self.tls
    }

    /// Returns the validated message limit used by this connection.
    pub fn config(&self) -> TransportConfig {
        self.config
    }

    /// Sends one payload without imposing a deadline.
    ///
    /// A send failure makes the connection terminal. A locally oversized
    /// payload is rejected before it is handed to tungstenite and does not
    /// invalidate the connection, so a smaller retry is safe.
    ///
    /// # Errors
    ///
    /// Returns `MessageTooLarge` before any write for an oversized payload,
    /// or `Send` for an I/O failure. A failed write may have been partially
    /// delivered, so the connection is terminal and the higher-level message
    /// outcome is uncertain.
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
    /// Terminal state is recorded by the connection guard; no send task is
    /// detached and callers must create a new connection to retry.
    pub async fn send(&mut self, payload: RawMessage) -> Result<(), Error> {
        self.send_inner(payload, None).await
    }

    /// Sends one payload before `deadline`.
    ///
    /// If the deadline expires, the connection is terminal because the caller
    /// cannot know whether the peer received a partial write. Dropping this
    /// future has the same terminal-state guarantee.
    ///
    /// # Errors
    ///
    /// Returns `MessageTooLarge`, `Send`, or `Timeout`. A timeout, I/O error,
    /// or cancellation makes delivery and the connection state terminal.
    ///
    /// # Blocking
    ///
    /// The write is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// The connection guard marks the transport terminal on timeout or
    /// cancellation; no detached write remains.
    pub async fn send_until(
        &mut self,
        payload: RawMessage,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.send_inner(payload, Some(deadline)).await
    }

    /// Receives the next binary or text payload without imposing a deadline.
    /// Ping and pong control frames are handled internally.
    ///
    /// `Ok(None)` is a terminal, clean peer-close/EOF result. Receive errors
    /// also make the connection terminal.
    ///
    /// # Errors
    ///
    /// Returns `Receive` for a framing or I/O failure. A clean peer close is
    /// reported as `Ok(None)` and is terminal.
    ///
    /// # Deadline and cancellation
    ///
    /// This future is cancellation-safe: dropping it before it resolves
    /// (e.g. a sibling `select!` branch winning) loses no buffered data and
    /// does not mark the connection terminal. Only a genuine timeout, I/O or
    /// protocol error, EOF, or peer close marks the connection terminal. A
    /// caller may safely construct a fresh `recv`/`recv_until` future on
    /// every `select!` iteration instead of pinning and reusing one.
    ///
    /// # Blocking
    ///
    /// Receiving is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// EOF or failure is recorded on the connection; no receive task is
    /// detached. A dropped-but-incomplete receive leaves no state behind
    /// either, since the underlying socket retains any partially-decoded
    /// frame.
    pub async fn recv(&mut self) -> Result<Option<RawMessage>, Error> {
        self.recv_inner(None).await
    }

    /// Receives the next payload before `deadline`.
    ///
    /// A genuine timeout makes the connection terminal. Callers that need to
    /// retry should create a new connection rather than reuse it.
    /// Cancellation (the future being dropped before it resolves) is not
    /// terminal — see the cancellation-safety note on [`Self::recv`].
    ///
    /// # Errors
    ///
    /// Returns `Receive` for a framing or I/O failure, `Timeout` when the
    /// caller-owned deadline expires, or `Ok(None)` for clean peer close.
    ///
    /// # Blocking
    ///
    /// Receiving is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// Timeout or failure leaves the connection terminal and releases the
    /// receive future's owned I/O state.
    pub async fn recv_until(&mut self, deadline: Instant) -> Result<Option<RawMessage>, Error> {
        self.recv_inner(Some(deadline)).await
    }

    /// Performs a clean close without imposing a deadline.
    ///
    /// Close is idempotent after EOF, peer close, or an earlier failure.
    ///
    /// # Errors
    ///
    /// Returns `Close` for a WebSocket close failure. A close error leaves the
    /// connection terminal and its delivery outcome is not retriable.
    ///
    /// # Deadline and cancellation
    ///
    /// This variant has no implicit deadline. Dropping the future leaves the
    /// connection terminal so callers cannot mistake an interrupted close for
    /// a completed one.
    ///
    /// # Blocking
    ///
    /// Closing is asynchronous and does not block an executor thread.
    ///
    /// # Cleanup
    ///
    /// Close is owned by this future and leaves no detached cleanup task.
    pub async fn close(&mut self) -> Result<(), Error> {
        self.close_inner(None).await
    }

    /// Performs a clean close before `deadline`.
    ///
    /// A close failure, timeout, or cancellation leaves the connection
    /// terminal. A caller may retry the higher-level operation only on a new
    /// connection.
    ///
    /// # Errors
    ///
    /// Returns `Close` for a WebSocket failure or `Timeout` when `deadline`
    /// expires.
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
            return Err(transport_client_err!(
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
                    return Err(transport_client_err!(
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
        result.map_err(|error| transport_client_err!(Send, "WebSocket send failed", error,))?;
        terminal.complete();
        Ok(())
    }

    // No `TerminalOnDrop`: a dropped poll loses no buffered data, so only
    // genuine terminal outcomes close, each via an explicit return.
    async fn recv_inner(&mut self, deadline: Option<Instant>) -> Result<Option<RawMessage>, Error> {
        self.ensure_open()?;
        loop {
            let next = match deadline {
                Some(deadline) => {
                    match timeout_at(TokioInstant::from_std(deadline), self.socket.next()).await {
                        Ok(next) => next,
                        Err(_) => {
                            return self.close_and_return(transport_client_err!(
                                Timeout,
                                "transport receive deadline expired",
                            ));
                        }
                    }
                }
                None => self.socket.next().await,
            };
            let Some(message) = next else {
                self.closed = true;
                return Ok(None);
            };
            let message = match message {
                Ok(message) => message,
                Err(error) => {
                    return self
                        .close_and_return(receive_error(error, self.config.max_message_size()));
                }
            };
            match message {
                Message::Binary(payload) => {
                    return Ok(Some(RawMessage::from_vec(payload.to_vec())));
                }
                Message::Text(payload) => {
                    return Ok(Some(RawMessage::from_bytes(payload.as_bytes())));
                }
                Message::Close(_) => {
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
                        return Err(transport_client_err!(
                            Timeout,
                            "transport close deadline expired",
                        ));
                    }
                }
            }
            None => self.socket.close(None).await,
        };
        result.map_err(|error| transport_client_err!(Close, "WebSocket close failed", error,))?;
        terminal.complete();
        self.closed = true;
        Ok(())
    }

    fn ensure_open(&self) -> Result<(), Error> {
        if self.closed {
            return Err(transport_client_err!(Closed, "transport is closed"));
        }
        Ok(())
    }

    /// Marks the connection closed and returns `err`.
    fn close_and_return<T>(&mut self, err: Error) -> Result<T, Error> {
        self.closed = true;
        Err(err)
    }

    /// Returns true after EOF, close, timeout, cancellation, or any I/O
    /// failure. Terminal connections cannot be retried.
    pub const fn is_closed(&self) -> bool {
        self.closed
    }
}

async fn connect_inner(
    url: &str,
    config: TransportConfig,
    deadline: Option<Instant>,
) -> Result<ClientTransport, Error> {
    let websocket_config = websocket_config(config);
    let connect = connect_async_with_config(url, Some(websocket_config), false);
    let result = match deadline {
        Some(deadline) => match timeout_at(TokioInstant::from_std(deadline), connect).await {
            Ok(result) => result,
            Err(_) => {
                return Err(transport_client_err!(
                    Timeout,
                    "transport connect deadline expired",
                ));
            }
        },
        None => connect.await,
    };
    let (socket, _) = result
        .map_err(|error| transport_client_err!(Connect, "WebSocket connection failed", error,))?;
    Ok(ClientTransport {
        socket,
        config,
        tls: is_tls_url(url),
        closed: false,
    })
}

fn websocket_config(config: TransportConfig) -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(config.max_message_size()))
        .max_frame_size(Some(config.max_message_size()))
}

fn is_tls_url(url: &str) -> bool {
    url.get(..6)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("wss://"))
}

fn receive_error(error: tokio_tungstenite::tungstenite::Error, configured_max: usize) -> Error {
    let too_long = match &error {
        tokio_tungstenite::tungstenite::Error::Capacity(
            tokio_tungstenite::tungstenite::error::CapacityError::MessageTooLong { size, max_size },
        ) => Some((*size, *max_size)),
        _ => None,
    };
    match too_long {
        Some((size, max_size)) => transport_client_err!(
            MessageTooLarge {
                size,
                max: max_size.min(configured_max),
            },
            "transport message exceeds the configured limit",
            error,
        ),
        None => transport_client_err!(Receive, "WebSocket receive failed", error,),
    }
}

/// Marks the connection's closed flag terminal if dropped before
/// `complete`. Used only by the write paths (`send`/`close`), where a
/// dropped-but-incomplete operation may have partially flushed a frame and
/// so must conservatively be treated as terminal. `recv` does not use this
/// guard: reads are safe to abandon mid-poll (see `recv_inner`).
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

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{ClientTransport, ErrorKind, RawMessage, TransportConfig, is_tls_url};
    use tokio::{
        task::{JoinError, JoinHandle},
        time::timeout,
    };
    use transport_server::{ErrorKind as ServerErrorKind, ServerConnection, ServerTransport};

    const FIXTURE_TIMEOUT: Duration = Duration::from_secs(1);

    #[test]
    fn identifies_tls_urls_only_by_the_tls_scheme() {
        assert!(is_tls_url("wss://example.test/socket"));
        assert!(is_tls_url("WSS://example.test/socket"));
        assert!(!is_tls_url("ws://example.test/socket"));
    }

    #[tokio::test]
    async fn loopback_round_trip_eof_close_and_smaller_retry() {
        let server = ServerTransport::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let address = server.local_addr().expect("local address");
        let accept = tokio::spawn(async move {
            server
                .accept_until(fixture_deadline())
                .await
                .expect("accept loopback")
        });
        let config = TransportConfig::new(1).expect("small config");
        let mut client = ClientTransport::connect_with_config(&format!("ws://{address}"), config)
            .await
            .expect("connect loopback");
        let mut connection = join_accept_fixture(accept).await;

        let oversized = RawMessage::from_vec(vec![0_u8; 2]);
        assert_eq!(config.max_message_size(), 1);
        assert!(
            matches!(client.send_until(oversized, fixture_deadline()).await, Err(error) if matches!(error.kind(), ErrorKind::MessageTooLarge { .. }))
        );
        client
            .send_until(RawMessage::from_vec(vec![1]), fixture_deadline())
            .await
            .expect("retry smaller payload");
        assert_eq!(
            connection
                .recv_until(fixture_deadline())
                .await
                .expect("receive")
                .expect("payload"),
            RawMessage::from_vec(vec![1])
        );

        client
            .close_until(fixture_deadline())
            .await
            .expect("client close");
        assert!(
            connection
                .recv_until(fixture_deadline())
                .await
                .expect("peer EOF")
                .is_none()
        );
        assert!(matches!(
            connection
                .send_until(RawMessage::from_vec(vec![1]), fixture_deadline())
                .await,
            Err(error) if matches!(error.kind(), ServerErrorKind::Closed)
        ));
        connection
            .close_until(fixture_deadline())
            .await
            .expect("server close after EOF");
    }

    #[tokio::test]
    async fn receive_timeout_is_terminal_and_cannot_be_retried() {
        let server = ServerTransport::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let address = server.local_addr().expect("local address");
        let accept = tokio::spawn(async move {
            server
                .accept_until(fixture_deadline())
                .await
                .expect("accept loopback")
        });
        let mut client = ClientTransport::connect(&format!("ws://{address}"))
            .await
            .expect("connect loopback");
        let _connection = join_accept_fixture(accept).await;
        let error = client
            .recv_until(Instant::now() + Duration::from_millis(1))
            .await
            .expect_err("receive should time out");
        assert!(matches!(error.kind(), ErrorKind::Timeout));
        assert!(client.is_closed());
        assert!(
            matches!(client.recv_until(fixture_deadline()).await, Err(error) if matches!(error.kind(), ErrorKind::Closed))
        );
    }

    #[tokio::test]
    async fn server_rejects_oversized_message_before_delivery() {
        let config = TransportConfig::new(1).expect("small config");
        let server = ServerTransport::bind_with_config("127.0.0.1:0", config)
            .await
            .expect("bind loopback");
        let address = server.local_addr().expect("local address");
        let accept = tokio::spawn(async move {
            server
                .accept_until(fixture_deadline())
                .await
                .expect("accept loopback")
        });
        let mut client = ClientTransport::connect(&format!("ws://{address}"))
            .await
            .expect("connect loopback");
        let mut connection = join_accept_fixture(accept).await;

        client
            .send_until(RawMessage::from_vec(vec![0_u8; 2]), fixture_deadline())
            .await
            .expect("client default limit allows two bytes");
        let error = connection
            .recv_until(fixture_deadline())
            .await
            .expect_err("server must reject oversized input");
        assert!(matches!(
            error.kind(),
            ServerErrorKind::MessageTooLarge { size: 2, max: 1 }
        ));
        assert!(connection.is_closed());
        assert!(matches!(
            connection.recv_until(fixture_deadline()).await,
            Err(error) if matches!(error.kind(), ServerErrorKind::Closed)
        ));
    }

    // Regression test: a select!-loss drop of recv_until must not close the
    // connection, and a later recv must still get the next message intact.
    #[tokio::test]
    async fn dropped_receive_future_does_not_close_the_connection() {
        let server = ServerTransport::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let address = server.local_addr().expect("local address");
        let accept = tokio::spawn(async move {
            server
                .accept_until(fixture_deadline())
                .await
                .expect("accept loopback")
        });
        let mut client = ClientTransport::connect(&format!("ws://{address}"))
            .await
            .expect("connect loopback");
        let mut connection = join_accept_fixture(accept).await;
        {
            let receive = client.recv_until(fixture_deadline());
            tokio::pin!(receive);
            tokio::select! {
                _ = &mut receive => panic!("receive unexpectedly completed"),
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
        assert!(
            !client.is_closed(),
            "a benign select!-loss drop must not close the connection"
        );

        connection
            .send_until(RawMessage::from_vec(vec![4, 5, 6]), fixture_deadline())
            .await
            .expect("server send");
        let message = client
            .recv_until(fixture_deadline())
            .await
            .expect("recv after drop")
            .expect("payload");
        assert_eq!(message, RawMessage::from_vec(vec![4, 5, 6]));
        assert!(!client.is_closed());
    }

    #[test]
    fn config_default_is_the_bounded_default() {
        assert_eq!(
            TransportConfig::default().max_message_size(),
            super::MAX_MESSAGE_SIZE
        );
    }

    #[test]
    fn public_transport_types_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<ClientTransport>();
        assert_send_sync::<super::Error>();
    }

    fn fixture_deadline() -> Instant {
        Instant::now() + FIXTURE_TIMEOUT
    }

    async fn join_accept_fixture(mut task: JoinHandle<ServerConnection>) -> ServerConnection {
        match timeout(FIXTURE_TIMEOUT, &mut task).await {
            Ok(result) => result.expect("accept task"),
            Err(_) => {
                let result = abort_and_drain_fixture(task).await;
                match result {
                    Ok(_) => {}
                    Err(error) if error.is_cancelled() => {}
                    Err(error) => panic!("accept task failed during drain: {error:?}"),
                }
                panic!("accept fixture join deadline");
            }
        }
    }

    async fn abort_and_drain_fixture<T>(task: JoinHandle<T>) -> Result<T, JoinError> {
        task.abort();
        task.await
    }

    #[tokio::test]
    async fn accept_fixture_timeout_aborts_and_drains_task() {
        let server = ServerTransport::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let accept = tokio::spawn(async move {
            server
                .accept_until(fixture_deadline())
                .await
                .expect("accept loopback")
        });
        let mut accept = accept;
        let _timeout = timeout(Duration::from_millis(1), &mut accept)
            .await
            .unwrap_err();
        let result = abort_and_drain_fixture(accept).await;
        assert!(matches!(result, Err(error) if error.is_cancelled()));
    }
}
