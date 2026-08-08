#![forbid(unsafe_code)]

use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use transport_base::{
    bytes::Bytes,
    futures_util::{SinkExt, StreamExt},
    runtime_base::tokio::net::TcpStream,
};

error_base::define_error!(
    Error,
    ErrorKind,
    transport_client_err {
        Connect,
        Send,
        Receive,
        Close,
        Closed
    }
);

/// A raw WebSocket client. Payloads are opaque bytes; protocol encoding and
/// secure-channel wrapping belong to callers.
pub struct ClientTransport {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    tls: bool,
    closed: bool,
}

impl ClientTransport {
    pub async fn connect(url: &str) -> Result<Self, Error> {
        let (socket, _) = connect_async(url).await.map_err(|error| {
            transport_client_err!(Connect, "WebSocket connection failed", error,)
        })?;
        Ok(Self {
            socket,
            tls: is_tls_url(url),
            closed: false,
        })
    }

    pub fn is_secure(&self) -> bool {
        self.tls
    }

    pub async fn send(&mut self, payload: Bytes) -> Result<(), Error> {
        if self.closed {
            return Err(transport_client_err!(Closed, "transport is closed"));
        }
        self.socket
            .send(Message::Binary(payload))
            .await
            .map_err(|error| transport_client_err!(Send, "WebSocket send failed", error,))
    }

    pub async fn recv(&mut self) -> Result<Option<Bytes>, Error> {
        loop {
            let Some(message) = self.socket.next().await else {
                self.closed = true;
                return Ok(None);
            };
            match message.map_err(|error| {
                transport_client_err!(Receive, "WebSocket receive failed", error,)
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
            .map_err(|error| transport_client_err!(Close, "WebSocket close failed", error,))?;
        self.closed = true;
        Ok(())
    }
}

fn is_tls_url(url: &str) -> bool {
    url.get(..6)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("wss://"))
}

pub mod prelude {
    pub use crate::{ClientTransport, Error, ErrorKind};
}

pub mod re_exports {
    pub use transport_base::bytes::Bytes;
}

#[cfg(test)]
mod tests {
    use super::is_tls_url;

    #[test]
    fn identifies_websocket_tls_urls() {
        assert!(is_tls_url("wss://example.test/socket"));
        assert!(is_tls_url("WSS://example.test/socket"));
        assert!(!is_tls_url("ws://example.test/socket"));
    }
}
