//! Output spools of running processes (S3-3 §6.3), as ports the binary composes.
use crate::prelude::*;

use std::{fmt, sync::Arc};

use base::BoxFuture;
use exec::OutputSpool;
use session::re_exports::{ItemId, ToolCallId};

/// Names one spool: a tool call, or a workspace item. The file is `logs/<key>.out`.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SpoolKey([u8; 16]);

impl SpoolKey {
    /// Wraps raw id bytes, as a spool listing returns them.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Returns the id bytes.
    pub const fn into_bytes(self) -> [u8; 16] {
        self.0
    }

    /// Returns the key as the tool call id that live output carries; an item's key
    /// keeps the item's bytes.
    pub const fn as_tool_call(self) -> ToolCallId {
        ToolCallId::from_bytes(self.0)
    }
}

impl From<ToolCallId> for SpoolKey {
    fn from(id: ToolCallId) -> Self {
        Self(id.into_bytes())
    }
}

impl From<ItemId> for SpoolKey {
    fn from(id: ItemId) -> Self {
        Self(id.into_bytes())
    }
}

impl fmt::Debug for SpoolKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&ToolCallId::from_bytes(self.0), formatter)
    }
}

/// One open spool. The executor appends and publishes through [`OutputSpool`].
///
/// An open, object-safe port. Appends are not fsynced; `publish` makes the content a
/// durable blob; `discard` removes the file after the referencing commit.
pub trait SessionSpool: OutputSpool {
    /// Reads the last `max` bytes, or fewer.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] on a read failure or a discarded spool. No side effects.
    fn tail(&self, max: usize) -> BoxFuture<'_, Result<Vec<u8>, Error>>;

    /// Removes the spool file; idempotent.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] on a removal failure; the file may remain and is removed by
    /// the next open's cleanup.
    fn discard(&self) -> BoxFuture<'_, Result<(), Error>>;
}

/// The session's spool directory. An open, object-safe port; the binary adapts the
/// session's blob store to it.
///
/// # Deadlines and cancellation
///
/// Callers bound each future; dropping one leaves at most an empty spool file.
pub trait SessionSpools: Send + Sync {
    /// Opens the spool of `key`, creating it or reattaching to a crashed run's file.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] on a filesystem failure; nothing was created then.
    fn open(&self, key: SpoolKey) -> BoxFuture<'_, Result<Arc<dyn SessionSpool>, Error>>;

    /// Lists the spools present on disk, for recovery and cleanup on open.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Blob`] on a directory read failure. No side effects.
    fn keys(&self) -> BoxFuture<'_, Result<Vec<SpoolKey>, Error>>;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn SessionSpool>();
    assert_send_sync::<dyn SessionSpools>();
};
