#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    master_err {
        Startup,
        Transport,
        Codec,
        Service,
        Protocol,
        SecureChannel,
        KeyStore,
        Unavailable,
        Pairing,
        Lifecycle,
        Model,
        Resource,
        Entropy,
    }
);

pub use config::{run_master, startup_error};

mod approvals;
mod chat_context;

#[macro_use]
mod config;
#[macro_use]
mod connection;
#[macro_use]
mod queue_wire;
#[macro_use]
mod streaming;
#[macro_use]
mod wire;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
fn error_frame_for_test(frame: &protocol::Frame, error: &Error) -> protocol::Frame {
    protocol::Frame::new(protocol::Message::Error {
        request_id: wire::request_id_for_frame(frame),
        error: wire::wire_error(error),
    })
}

#[cfg(test)]
mod tests;
