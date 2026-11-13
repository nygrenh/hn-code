//! The raw transport the endpoint consumes: opaque binary messages with caller deadlines.
//!
//! These traits are open and object-safe; [`WsListener`] adapts the WebSocket server
//! transport. Implementations own no protocol, crypto or persistence policy.
use crate::prelude::*;

use std::{fmt, net::IpAddr, time::Instant};

use base::BoxFuture;
use transport_base::RawMessage;
use transport_server::{ServerConnectionReader, ServerConnectionWriter, ServerTransport};

/// The outcome of one receive.
#[derive(Debug)]
pub enum RecvOutcome {
    /// One whole message.
    Message(RawMessage),
    /// The peer closed or the connection failed; nothing more arrives.
    Closed,
    /// The deadline passed with nothing consumed; the caller may receive again.
    TimedOut,
}

/// The receiving half of one raw connection.
pub trait RawReader: Send {
    /// Receives one message before `deadline`.
    ///
    /// Cancel-safe: dropping the future consumes nothing.
    fn recv_until(&mut self, deadline: Instant) -> BoxFuture<'_, RecvOutcome>;
}

/// The sending half of one raw connection.
pub trait RawWriter: Send {
    /// Sends one message before `deadline`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Transport`] when the message was not sent; the connection is then
    /// terminal. [`ErrorKind::Timeout`] when the deadline passed, also terminal.
    fn send_until(
        &mut self,
        message: RawMessage,
        deadline: Instant,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Closes the connection before `deadline`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Transport`] or [`ErrorKind::Timeout`]; the connection is closed anyway.
    fn close_until(&mut self, deadline: Instant) -> BoxFuture<'_, Result<(), Error>>;
}

/// An accepted raw connection and the peer's source address, when known.
pub struct Accepted {
    reader: Box<dyn RawReader>,
    writer: Box<dyn RawWriter>,
    peer: Option<IpAddr>,
}

impl fmt::Debug for Accepted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Accepted")
            .field("peer", &self.peer)
            .finish_non_exhaustive()
    }
}

impl Accepted {
    /// Pairs the halves of one connection. `peer` keys the per-address pairing throttle.
    pub fn new(
        reader: Box<dyn RawReader>,
        writer: Box<dyn RawWriter>,
        peer: Option<IpAddr>,
    ) -> Self {
        Self {
            reader,
            writer,
            peer,
        }
    }

    /// The source address, when the transport knows it.
    pub const fn peer(&self) -> Option<IpAddr> {
        self.peer
    }

    /// The halves and the source address.
    pub fn into_parts(self) -> (Box<dyn RawReader>, Box<dyn RawWriter>, Option<IpAddr>) {
        (self.reader, self.writer, self.peer)
    }
}

/// A source of raw connections.
pub trait RawListener: Send + Sync {
    /// Waits for the next connection.
    ///
    /// Cancel-safe: dropping the future accepts nothing and leaves the listener usable.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Transport`] for a failed accept; the listener stays usable.
    fn accept(&self) -> BoxFuture<'_, Result<Accepted, Error>>;
}

/// [`RawListener`] over the WebSocket server transport.
///
/// The transport does not report source addresses, so the per-address pairing throttle
/// does not apply to its connections; the per-key throttle and the unpaired cap do.
#[derive(Debug)]
pub struct WsListener(ServerTransport);

impl WsListener {
    /// Wraps a bound server transport.
    pub const fn new(transport: ServerTransport) -> Self {
        Self(transport)
    }

    /// The bound transport.
    pub const fn transport(&self) -> &ServerTransport {
        &self.0
    }
}

impl RawListener for WsListener {
    fn accept(&self) -> BoxFuture<'_, Result<Accepted, Error>> {
        Box::pin(async move {
            // The deadline only bounds one wait; callers loop and select on their own token.
            let deadline = Instant::now() + std::time::Duration::from_secs(3600);
            let connection = self.0.accept_until(deadline).await.map_err(|source| {
                master_endpoint_err!(Transport, "connection not accepted", source)
            })?;
            let (reader, writer) = connection.into_split();
            Ok(Accepted::new(
                Box::new(WsReader(reader)),
                Box::new(WsWriter(writer)),
                None,
            ))
        })
    }
}

struct WsReader(ServerConnectionReader);

impl RawReader for WsReader {
    fn recv_until(&mut self, deadline: Instant) -> BoxFuture<'_, RecvOutcome> {
        Box::pin(async move {
            match self.0.recv_until(deadline).await {
                Ok(Some(message)) => RecvOutcome::Message(message),
                Ok(None) => RecvOutcome::Closed,
                Err(error) if error.kind() == transport_server::ErrorKind::Timeout => {
                    RecvOutcome::TimedOut
                }
                Err(_failed) => RecvOutcome::Closed,
            }
        })
    }
}

struct WsWriter(ServerConnectionWriter);

impl RawWriter for WsWriter {
    fn send_until(
        &mut self,
        message: RawMessage,
        deadline: Instant,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            self.0
                .send_until(message, deadline)
                .await
                .map_err(transport_error)
        })
    }

    fn close_until(&mut self, deadline: Instant) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move { self.0.close_until(deadline).await.map_err(transport_error) })
    }
}

fn transport_error(source: transport_server::Error) -> Error {
    if source.kind() == transport_server::ErrorKind::Timeout {
        master_endpoint_err!(Timeout, "transport deadline expired", source)
    } else {
        master_endpoint_err!(Transport, "transport failed", source)
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send::<Accepted>();
    assert_send::<Box<dyn RawReader>>();
    assert_send::<Box<dyn RawWriter>>();
    assert_send_sync::<WsListener>();
    assert_send_sync::<Box<dyn RawListener>>();
};
