use crate::prelude::*;
use tokio_tungstenite::tungstenite::{
    error::CapacityError, error::Error as WebSocketError, protocol::WebSocketConfig,
};

pub(crate) fn websocket_config(config: TransportConfig) -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(config.max_message_size()))
        .max_frame_size(Some(config.max_message_size()))
}

pub(crate) fn ensure_open(state: &transport_base::ConnectionState) -> Result<(), Error> {
    if state.is_closed() {
        return Err(transport_server_err!(Closed, "transport is closed"));
    }
    Ok(())
}

pub(crate) fn receive_error(error: WebSocketError, configured_max: usize) -> Error {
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
