#![forbid(unsafe_code)]

pub use bytes;
pub use futures_util;
pub use runtime_base;
pub use tokio_tungstenite;

pub type RawMessage = bytes::Bytes;

pub mod prelude {
    pub use crate::RawMessage;
    pub use bytes::{Buf, BufMut, Bytes, BytesMut};
    pub use tokio_tungstenite::tungstenite;
}

pub mod re_exports {
    pub use bytes;
    pub use futures_util;
    pub use runtime_base;
    pub use tokio_tungstenite;
}
