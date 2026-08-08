#![forbid(unsafe_code)]

use transport_base::{
    bytes::Bytes,
    futures_util::{SinkExt, StreamExt},
    runtime_base::tokio::net::{TcpListener, TcpStream},
    tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message},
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
        Closed
    }
);

pub struct ServerTransport {
    listener: TcpListener,
}

impl ServerTransport {
    pub async fn bind(address: &str) -> Result<Self, Error> {
        let listener = TcpListener::bind(address).await.map_err(|error| {
            transport_server_err!(Bind, "failed to bind WebSocket server", error,)
        })?;
        Ok(Self { listener })
    }

    pub fn local_addr(&self) -> Result<std::net::SocketAddr, Error> {
        self.listener
            .local_addr()
            .map_err(|error| transport_server_err!(Bind, "failed to read server address", error,))
    }

    /// Stops accepting new connections by dropping the listener.
    pub fn shutdown(self) {}

    pub async fn accept(&self) -> Result<ServerConnection, Error> {
        let (stream, _) = self.listener.accept().await.map_err(|error| {
            transport_server_err!(Accept, "failed to accept TCP connection", error,)
        })?;
        let socket = accept_async(stream)
            .await
            .map_err(|error| transport_server_err!(Accept, "WebSocket handshake failed", error,))?;
        Ok(ServerConnection {
            socket,
            closed: false,
        })
    }
}

/// A raw WebSocket server connection. Payloads are opaque bytes and are not
/// encrypted; secure-channel wrapping must happen above this crate.
pub struct ServerConnection {
    socket: WebSocketStream<TcpStream>,
    closed: bool,
}

impl ServerConnection {
    pub fn is_secure(&self) -> bool {
        false
    }

    pub async fn send(&mut self, payload: Bytes) -> Result<(), Error> {
        if self.closed {
            return Err(transport_server_err!(Closed, "transport is closed"));
        }
        self.socket
            .send(Message::Binary(payload))
            .await
            .map_err(|error| transport_server_err!(Send, "WebSocket send failed", error,))
    }

    pub async fn recv(&mut self) -> Result<Option<Bytes>, Error> {
        loop {
            let Some(message) = self.socket.next().await else {
                self.closed = true;
                return Ok(None);
            };
            match message.map_err(|error| {
                transport_server_err!(Receive, "WebSocket receive failed", error,)
            })? {
                Message::Binary(payload) => return Ok(Some(payload)),
                Message::Text(payload) => {
                    return Ok(Some(Bytes::copy_from_slice(payload.as_bytes())));
                }
                Message::Close(_) => {
                    self.closed = true;
                    return Ok(None);
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }

    pub async fn close(&mut self) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        self.socket
            .close(None)
            .await
            .map_err(|error| transport_server_err!(Close, "WebSocket close failed", error,))?;
        self.closed = true;
        Ok(())
    }
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, ServerConnection, ServerTransport};
}

pub mod re_exports {
    pub use transport_base::bytes::Bytes;
}
