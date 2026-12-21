//! Private bounded frames exchanged by the script adapter and helper process.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    frame_err {
        Io,
        TooLarge,
        Truncated,
        InvalidEncoding,
        InvalidRange,
        InvalidChunk,
        Protocol,
        Deadline
    }
);

pub use catalog::{Catalog, decode_catalog, encode_catalog};
pub use codec::{decode, decode_message, encode, encode_message, read_frame, write_frame};
pub use conversation::{Conversation, Endpoint, Phase};
pub use dto::{
    AbortReason, BUILD_ID, CallResult, Envelope, MAX_CHUNK_BYTES, MAX_FRAME_BYTES, MAX_PRINT_BYTES,
    MAX_SOURCE_BYTES, MAX_TEXT_BYTES, Message, PROTOCOL_VERSION, SafeError, ScriptId, Sequence,
    SourceRange, StateOperation, TerminalStatus, TransferKind,
};
pub use transfer::TransferReceiver;
pub use value::Value;

mod catalog;
mod codec;
mod conversation;
mod dto;
mod prelude;
#[cfg(test)]
mod tests;
mod transfer;
mod value;
