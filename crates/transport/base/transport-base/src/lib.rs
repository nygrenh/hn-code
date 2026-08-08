#![forbid(unsafe_code)]

pub use bytes;
pub use tokio_tungstenite;

pub mod prelude {
    pub use bytes::{Buf, BufMut, Bytes, BytesMut};
    pub use tokio_tungstenite::tungstenite;
}

pub mod re_exports {
    pub use bytes;
    pub use tokio_tungstenite;
}
