//! The master's per-connection protocol server (S3-2, S3-1 §5.1-§5.3, §7).
//!
//! [`Endpoint::start`] accepts connections from a [`RawListener`], runs the Noise XX
//! responder with the master-bound prologue, negotiates `Hello`/`Welcome`, admits unpaired
//! peers under their own cap, deadline and throttle, and then serves multiplexed requests and
//! subscriptions against a [`MasterRuntime`](master_runtime::MasterRuntime). This crate is
//! the only server-side place where protocol DTOs meet domain types (`wire`), and
//! [`wire_error`] is the one function that maps runtime errors to wire error codes.
//!
//! The endpoint indexes live connections by device: a committed `RevokeDevice` closes
//! every connection of that device with `Goodbye{revoked}` (the caller's own after its
//! reply) and refuses its later `Hello` with `Reject{unauthorized}`.
//!
//! [`AdminSocket`] serves the local `admin.sock` (decision E-P3-1): `CreateInvite`, answered
//! with a `hn-code://pair?…` link, and a local `RevokeDevice` that may revoke the last device
//! and closes its connections through [`Endpoint::connections`]. [`request_invite`] and
//! [`request_revoke`] are its clients.
//!
//! Error kinds: `Invalid` (a rejected value), `Transport`, `Handshake`, `Protocol`,
//! `Admin` (the admin socket refused), `Io`, `Timeout`, `ShuttingDown`, `Upload` (a staged
//! upload refused, with its [`UploadFault`]), `Entropy` and `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    master_endpoint_err {
        Invalid { field: &'static str },
        Transport,
        Handshake,
        Protocol,
        Admin,
        Io,
        Timeout,
        ShuttingDown,
        Upload { fault: UploadFault },
        Entropy,
        Internal
    }
);

pub use admin::{
    ADMIN_SOCKET_NAME, AdminRevocation, AdminSocket, InviteLink, admin_socket_path, invite_link,
    request_invite, request_revoke,
};
pub use admission::DeviceConnections;
pub use blobs::{BlobReader, StoreBlobReader};
pub use config::{EndpointConfig, EndpointConfigParts};
pub use endpoint::Endpoint;
pub use transport::{Accepted, RawListener, RawReader, RawWriter, RecvOutcome, WsListener};
pub use uploads::{BlobUploads, StoreUploads, UploadFault};
pub use wire::errors::wire_error;

mod admin;
mod admission;
mod blobs;
mod config;
mod conn;
mod endpoint;
mod error;
mod transport;
mod uploads;
mod wire;

pub mod prelude;
pub mod re_exports;
