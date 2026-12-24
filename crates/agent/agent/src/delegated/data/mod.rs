//! Scoped branch-data reads, buffered store operations and printed output.
use crate::prelude::*;

use base::BoxFuture;
use std::fmt;

/// Largest bytes of one range read, the frame bound of the helper protocol.
pub const MAX_RANGE_BYTES: u32 = 32 * 1024;

/// Largest store key, in bytes.
pub const MAX_STORE_KEY_BYTES: usize = 256;

/// Largest store value, in bytes.
pub const MAX_STORE_VALUE_BYTES: usize = 256 * 1024;

/// A bounded byte range of a stored output.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ByteRange {
    offset: u64,
    len: u32,
}

impl ByteRange {
    /// Validates the range.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `len` is zero or exceeds
    /// [`MAX_RANGE_BYTES`], or `offset + len` overflows. No side effects.
    pub fn try_new(offset: u64, len: u32) -> Result<Self, Error> {
        if len == 0 || len > MAX_RANGE_BYTES || offset.checked_add(u64::from(len)).is_none() {
            return Err(agent_err!(InvalidRequest, "byte range is invalid"));
        }
        Ok(Self { offset, len })
    }

    /// Returns the first byte offset.
    pub const fn offset(self) -> u64 {
        self.offset
    }

    /// Returns the most bytes to read.
    pub const fn len(self) -> u32 {
        self.len
    }

    /// Always false: a range holds at least one byte.
    pub const fn is_empty(self) -> bool {
        false
    }
}

/// Bytes read from a stored output, with what is held of it.
#[derive(Clone, Eq, PartialEq)]
pub struct RangeRead {
    bytes: Vec<u8>,
    capture: OutputCapture,
}

impl RangeRead {
    /// Bundles a read of an output held whole; `bytes` is empty at or past the end.
    pub const fn new(bytes: Vec<u8>, total: u64) -> Self {
        Self {
            bytes,
            capture: OutputCapture::complete(total),
        }
    }

    /// Replaces what is known of the output's capture.
    #[must_use]
    pub const fn with_capture(mut self, capture: OutputCapture) -> Self {
        self.capture = capture;
        self
    }

    /// Returns the bytes read.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the full size of the stored output.
    pub const fn total(&self) -> u64 {
        self.capture.captured_bytes
    }

    /// Returns how much of the original output is stored.
    pub const fn capture(&self) -> &OutputCapture {
        &self.capture
    }
}

impl fmt::Debug for RangeRead {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RangeRead")
            .field("bytes", &self.bytes.len())
            .field("capture", &self.capture)
            .finish()
    }
}

/// Reads of committed output the engine granted to this script.
///
/// Only handles for calls of the current invocation or prior script output on
/// the current branch ancestry are readable; no digest or path is accepted.
pub trait BranchReads: Send + Sync {
    /// Reads `range` of the stored output `handle` names. Offsets count stored bytes.
    ///
    /// A call whose output was lost gives no bytes and [`crate::CaptureState::Missing`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for a handle that is not granted
    /// and [`ErrorKind::Blobs`] when the stored output cannot be read.
    /// Read-only; dropping the future has no effect.
    fn read_range<'a>(
        &'a self,
        handle: OutputHandle,
        range: ByteRange,
    ) -> BoxFuture<'a, Result<RangeRead, Error>>;

    /// Finds calls of the current branch, newest first.
    ///
    /// Leaves out the asking script and its calls, unless `query` names an id.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Blobs`] when the rows cannot be read in time.
    /// Read-only; dropping the future has no effect.
    fn find_calls(&self, query: CallQuery) -> BoxFuture<'_, Result<Vec<CallRow>, Error>>;

    /// Reads what is kept of the ended call `handle` names.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for a call that does not exist, is on another
    /// branch or has not ended, and [`ErrorKind::Blobs`] when its result is lost or cannot
    /// be read. Read-only; dropping the future has no effect.
    fn read_result(&self, handle: OutputHandle) -> BoxFuture<'_, Result<KeptResult, Error>>;
}

/// A validated store key.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StoreKey(String);

impl StoreKey {
    /// Validates a key.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an empty key, one over
    /// [`MAX_STORE_KEY_BYTES`] or one with a control character. No side effects.
    pub fn try_new(key: impl Into<String>) -> Result<Self, Error> {
        let key = key.into();
        if !crate::text::is_label(&key, MAX_STORE_KEY_BYTES) {
            return Err(agent_err!(InvalidRequest, "store key is invalid"));
        }
        Ok(Self(key))
    }

    /// Borrows the key.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for StoreKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

/// A validated store value.
#[derive(Clone, Eq, PartialEq)]
pub struct StoreValue(Vec<u8>);

impl StoreValue {
    /// Validates a value.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] over [`MAX_STORE_VALUE_BYTES`].
    /// No side effects.
    pub fn try_new(value: Vec<u8>) -> Result<Self, Error> {
        if value.len() > MAX_STORE_VALUE_BYTES {
            return Err(agent_err!(InvalidRequest, "store value is too large"));
        }
        Ok(Self(value))
    }

    /// Borrows the bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for StoreValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoreValue")
            .field("bytes", &self.0.len())
            .finish()
    }
}

/// A buffered store operation; applied only if the parent completes Ok.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoreOp {
    /// Sets `key` to `value`.
    Put {
        /// The key.
        key: StoreKey,
        /// The new value.
        value: StoreValue,
    },
    /// Removes `key`.
    Delete {
        /// The key.
        key: StoreKey,
    },
}

/// The per-branch store as one script sees it. Open and object-safe.
pub trait ScriptStore: Send + Sync {
    /// Reads `key`, seeing this invocation's staged operations first.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Blobs`] when the stored value cannot be read.
    /// Read-only; dropping the future has no effect.
    fn load<'a>(&'a self, key: &'a StoreKey) -> BoxFuture<'a, Result<Option<StoreValue>, Error>>;

    /// Buffers `op`; nothing is durable until the parent completes Ok.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when the buffered total is over
    /// the implementation's bound. The buffer is unchanged on error.
    fn stage(&self, op: StoreOp) -> Result<(), Error>;
}

/// Takes the plan a script proposes for the user to decide on. Open and object-safe.
///
/// A script only has it in a mode where the user expects a plan.
pub trait ScriptProposals: Send + Sync {
    /// Returns the most bytes of a plan's text.
    fn max_plan_bytes(&self) -> usize;

    /// Buffers a plan; the user sees it once the script succeeded.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when the title or the text is blank or too long,
    /// or when this script proposed a plan already. The buffer is unchanged on error.
    fn propose(&self, title: &str, plan: &str) -> Result<(), Error>;
}

/// Whether printed text was kept.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutputWrite {
    /// The text was recorded.
    Accepted,
    /// The output bound was reached; this and later text is dropped.
    Truncated,
}

/// The bounded printed output of one script. Open and object-safe.
pub trait ScriptOutput: Send + Sync {
    /// Records `text` printed by the script. Never blocks and never fails.
    fn print(&self, text: &str) -> OutputWrite;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn BranchReads>();
    assert_send_sync::<dyn ScriptStore>();
    assert_send_sync::<dyn ScriptProposals>();
    assert_send_sync::<dyn ScriptOutput>();
};
