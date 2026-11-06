use crate::prelude::*;
use std::{fmt, time::Instant};

use crate::support::{ensure_open, is_tls_url, receive_error, websocket_config};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use runtime_base::tokio::net::TcpStream;
use runtime_base::tokio::time::{Instant as TokioInstant, timeout_at};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config, tungstenite::Message,
};
use transport_base::{ConnectionState, TerminalGuard};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A raw WebSocket client connection with both halves in one value.
///
/// Use [`Self::into_split`] to drive reading and writing from separate tasks.
pub struct ClientTransport {
    reader: ClientReader,
    writer: ClientWriter,
    tls: bool,
}

impl fmt::Debug for ClientTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientTransport")
            .field("config", &self.reader.config)
            .field("tls", &self.tls)
            .field("cause", &self.cause())
            .finish_non_exhaustive()
    }
}

impl ClientTransport {
    /// Connects with the default message limit before `deadline`.
    ///
    /// # Errors
    ///
    /// `Connect` for URL, DNS, TCP, TLS or handshake failures; `Timeout` when
    /// `deadline` expires.
    ///
    /// # Cancellation
    ///
    /// Failure, timeout and cancellation drop the in-progress attempt: no
    /// connection is returned and nothing is detached. A new attempt may use
    /// a fresh deadline.
    pub async fn connect_until(url: &str, deadline: Instant) -> Result<Self, Error> {
        Self::connect_with_config_until(url, TransportConfig::default(), deadline).await
    }

    /// Connects with a validated configuration before `deadline`.
    ///
    /// # Errors
    ///
    /// As [`Self::connect_until`].
    ///
    /// # Cancellation
    ///
    /// As [`Self::connect_until`].
    pub async fn connect_with_config_until(
        url: &str,
        config: TransportConfig,
        deadline: Instant,
    ) -> Result<Self, Error> {
        let connect = connect_async_with_config(url, Some(websocket_config(config)), false);
        let (socket, _) = timeout_at(TokioInstant::from_std(deadline), connect)
            .await
            .map_err(|elapsed| {
                transport_client_err!(Timeout, "transport connect deadline expired", elapsed,)
            })?
            .map_err(|error| {
                transport_client_err!(Connect, "WebSocket connection failed", error,)
            })?;
        let (sink, stream) = futures_util::StreamExt::split(socket);
        let state = ConnectionState::new();
        Ok(Self {
            reader: ClientReader {
                stream,
                config,
                state: state.clone(),
            },
            writer: ClientWriter {
                sink,
                config,
                state,
            },
            tls: is_tls_url(url),
        })
    }

    /// Returns true only when connected through a `wss://` endpoint. This is
    /// not a protocol-authentication query.
    pub fn is_tls(&self) -> bool {
        self.tls
    }

    /// Returns the validated message limit used by this connection.
    pub fn config(&self) -> TransportConfig {
        self.reader.config
    }

    /// Returns whether the connection is terminal.
    pub fn is_closed(&self) -> bool {
        self.reader.is_closed()
    }

    /// Returns the terminal cause, or `None` while open.
    pub fn cause(&self) -> Option<CloseCause> {
        self.reader.cause()
    }

    /// Sends one binary message before `deadline`.
    ///
    /// # Errors
    ///
    /// As [`ClientWriter::send_until`].
    pub async fn send_until(
        &mut self,
        payload: RawMessage,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.writer.send_until(payload, deadline).await
    }

    /// Receives the next message before `deadline`.
    ///
    /// # Errors
    ///
    /// As [`ClientReader::recv_until`].
    pub async fn recv_until(&mut self, deadline: Instant) -> Result<Option<RawMessage>, Error> {
        self.reader.recv_until(deadline).await
    }

    /// Closes locally before `deadline`.
    ///
    /// # Errors
    ///
    /// As [`ClientWriter::close_until`].
    pub async fn close_until(&mut self, deadline: Instant) -> Result<(), Error> {
        self.writer.close_until(deadline).await
    }

    /// Splits into read and write halves that can run in separate tasks.
    /// The halves share one terminal state. Splitting performs no I/O.
    pub fn into_split(self) -> (ClientReader, ClientWriter) {
        (self.reader, self.writer)
    }
}

/// The read half of a client connection.
pub struct ClientReader {
    stream: SplitStream<Socket>,
    config: TransportConfig,
    state: ConnectionState,
}

impl fmt::Debug for ClientReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientReader")
            .field("config", &self.config)
            .field("cause", &self.cause())
            .finish_non_exhaustive()
    }
}

impl ClientReader {
    /// Returns whether the connection is terminal for either half.
    pub fn is_closed(&self) -> bool {
        self.state.is_closed()
    }

    /// Returns the terminal cause, or `None` while open.
    pub fn cause(&self) -> Option<CloseCause> {
        self.state.cause()
    }

    /// Receives the next binary message before `deadline`.
    ///
    /// `Ok(None)` means the peer closed or the stream ended; the connection
    /// is then terminal with `PeerClosed`. Ping and pong are handled
    /// internally.
    ///
    /// # Errors
    ///
    /// - `Timeout`: the deadline expired. Not terminal; no message was
    ///   consumed and the call may be repeated.
    /// - `MessageTooLarge`: the peer exceeded the limit. Terminal (`Failed`).
    /// - `Receive`: framing or I/O failure, or a text message. Terminal.
    /// - `Closed`: the connection was already terminal.
    ///
    /// # Cancellation
    ///
    /// Cancellation-safe: dropping the future loses no data and leaves the
    /// connection open, so it may be used as a `select!` branch.
    pub async fn recv_until(&mut self, deadline: Instant) -> Result<Option<RawMessage>, Error> {
        ensure_open(&self.state)?;
        loop {
            let next = timeout_at(TokioInstant::from_std(deadline), self.stream.next())
                .await
                .map_err(|elapsed| {
                    transport_client_err!(Timeout, "transport receive deadline expired", elapsed,)
                })?;
            let Some(message) = next else {
                self.state.close(CloseCause::PeerClosed);
                return Ok(None);
            };
            let message = message.map_err(|error| {
                self.state.close(CloseCause::Failed);
                receive_error(error, self.config.max_message_size())
            })?;
            match message {
                Message::Binary(payload) => {
                    return Ok(Some(RawMessage::from_vec(payload.to_vec())));
                }
                Message::Close(_) => {
                    self.state.close(CloseCause::PeerClosed);
                    return Ok(None);
                }
                Message::Text(_) => {
                    self.state.close(CloseCause::Failed);
                    return Err(transport_client_err!(
                        Receive,
                        "text message on a binary transport",
                    ));
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }
}

/// The write half of a client connection.
pub struct ClientWriter {
    sink: SplitSink<Socket, Message>,
    config: TransportConfig,
    state: ConnectionState,
}

impl fmt::Debug for ClientWriter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientWriter")
            .field("config", &self.config)
            .field("cause", &self.cause())
            .finish_non_exhaustive()
    }
}

impl ClientWriter {
    /// Returns whether the connection is terminal for either half.
    pub fn is_closed(&self) -> bool {
        self.state.is_closed()
    }

    /// Returns the terminal cause, or `None` while open.
    pub fn cause(&self) -> Option<CloseCause> {
        self.state.cause()
    }

    /// Sends one binary message before `deadline`.
    ///
    /// # Errors
    ///
    /// - `MessageTooLarge`: payload over the limit; nothing was written and
    ///   the connection stays open.
    /// - `Timeout`: the deadline expired. Terminal (`Failed`): a partial
    ///   frame may have been written.
    /// - `Send`: I/O failure. Terminal.
    /// - `Closed`: the connection was already terminal.
    ///
    /// # Cancellation
    ///
    /// Dropping the future is terminal (`Failed`) for the same reason as a
    /// timeout. Delivery is uncertain after any error here.
    pub async fn send_until(
        &mut self,
        payload: RawMessage,
        deadline: Instant,
    ) -> Result<(), Error> {
        ensure_open(&self.state)?;
        if payload.len() > self.config.max_message_size() {
            return Err(transport_client_err!(
                MessageTooLarge {
                    size: payload.len(),
                    max: self.config.max_message_size()
                },
                "transport message exceeds the configured limit",
            ));
        }
        let guard = TerminalGuard::new(&self.state);
        timeout_at(
            TokioInstant::from_std(deadline),
            self.sink.send(Message::Binary(payload.into_vec().into())),
        )
        .await
        .map_err(|elapsed| {
            transport_client_err!(Timeout, "transport send deadline expired", elapsed,)
        })?
        .map_err(|error| transport_client_err!(Send, "WebSocket send failed", error,))?;
        guard.complete();
        Ok(())
    }

    /// Closes the connection locally before `deadline`.
    ///
    /// Idempotent: returns `Ok` if the connection is already terminal.
    /// Success records `LocalClosed` for both halves.
    ///
    /// # Errors
    ///
    /// `Close` for a WebSocket failure or `Timeout` when the deadline
    /// expires; either leaves the connection terminal (`Failed`).
    ///
    /// # Cancellation
    ///
    /// Dropping the future leaves the connection terminal (`Failed`).
    pub async fn close_until(&mut self, deadline: Instant) -> Result<(), Error> {
        if self.state.is_closed() {
            return Ok(());
        }
        let guard = TerminalGuard::new(&self.state);
        timeout_at(TokioInstant::from_std(deadline), self.sink.close())
            .await
            .map_err(|elapsed| {
                transport_client_err!(Timeout, "transport close deadline expired", elapsed,)
            })?
            .map_err(|error| transport_client_err!(Close, "WebSocket close failed", error,))?;
        guard.complete();
        self.state.close(CloseCause::LocalClosed);
        Ok(())
    }
}
