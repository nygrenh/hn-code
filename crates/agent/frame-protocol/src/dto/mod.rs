use crate::prelude::*;

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;
pub const BUILD_ID: &str = concat!(env!("CARGO_PKG_VERSION"), ":monty-275ef38d:frame-8");
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_CHUNK_BYTES: usize = 32 * 1024;
pub const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_PRINT_BYTES: u32 = 8 * 1024 * 1024;
/// Must equal `agent::MAX_SCRIPT_SOURCE_BYTES`, which the helper cannot link; the adapter checks it.
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
/// Levels of a storable value, the innermost scalar included; its stored form nests three times as deep.
pub const MAX_STORED_LEVELS: usize = 40;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScriptId(pub [u8; 16]);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Sequence(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceRange {
    pub start: u32,
    pub end: u32,
}

impl SourceRange {
    /// # Errors
    /// Rejects reversed or out-of-source ranges.
    /// # Panics
    /// Does not panic.
    pub fn validate(self, source_len: usize) -> Result<Self, Error> {
        if self.start > self.end || self.end as usize > source_len {
            return Err(frame_err!(InvalidRange, "invalid source range"));
        }
        Ok(self)
    }
    /// Returns whether `other` lies inside this range.
    pub const fn contains(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }
    /// Validates byte bounds and UTF-8 endpoints against the actual source.
    ///
    /// # Errors
    /// Invalid byte range or character boundary.
    /// # Panics
    /// Does not panic.
    pub fn validate_source(self, source: &str) -> Result<Self, Error> {
        self.validate(source.len())?;
        if !source.is_char_boundary(self.start as usize)
            || !source.is_char_boundary(self.end as usize)
        {
            return Err(frame_err!(InvalidRange, "range splits a source character"));
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub script_id: ScriptId,
    pub sequence: Sequence,
    pub phase: Phase,
    pub message: Message,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Message {
    Hello {
        protocol: u16,
        build_id: String,
    },
    HelloAck {
        protocol: u16,
        build_id: String,
    },
    Run {
        source_bytes: u32,
        catalog_bytes: u32,
        max_output_bytes: u32,
        /// `None` when the master serves no files.
        files: Option<FilesStart>,
    },
    TransferStart {
        transfer_id: u64,
        kind: TransferKind,
        total_bytes: u32,
    },
    TransferChunk {
        transfer_id: u64,
        offset: u32,
        bytes: Vec<u8>,
        final_chunk: bool,
    },
    Transferred {
        transfer_id: u64,
        kind: TransferKind,
    },
    TransferAck {
        transfer_id: u64,
    },
    StartupAck,
    CheckDiagnostic {
        message: String,
    },
    ComputeReady,
    ComputeStart {
        lease_ms: u32,
    },
    Resume,
    Call {
        call_id: u64,
        name: String,
        args: Vec<u8>,
        site: CallSite,
        range: SourceRange,
    },
    Blocked {
        #[serde(deserialize_with = "crate::codec::bounded_vec")]
        call_ids: Vec<u64>,
        await_range: SourceRange,
    },
    Results {
        #[serde(deserialize_with = "crate::codec::bounded_vec")]
        items: Vec<CallResult>,
    },
    State {
        /// Increases over state and file requests together.
        request_id: u64,
        operation: StateOperation,
        key: String,
        value: Option<Value>,
    },
    StateResult {
        request_id: u64,
        result: Result<Value, SafeError>,
    },
    File {
        /// Increases over state and file requests together.
        request_id: u64,
        /// The Python call that needs the file.
        range: SourceRange,
        request: FileRequest,
    },
    FileResult {
        request_id: u64,
        result: Result<FileValue, FileFailure>,
    },
    Print {
        bytes: Vec<u8>,
        final_value: bool,
    },
    Terminal {
        status: TerminalStatus,
        diagnostic: Option<String>,
    },
    TerminalAck,
    Abort {
        reason: AbortReason,
    },
    AbortAck,
}

/// How the source consumes the value of one tool call, as the helper read it from the syntax tree.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CallSite {
    /// Nothing proves the call is awaited.
    Unproven,
    /// The call is the direct operand of an `await`.
    Awaited,
    /// The call is a direct argument of the `asyncio.gather` that `await_range` awaits.
    Gathered {
        await_range: SourceRange,
        /// One evaluation of the gather may issue the call many times.
        repeats: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TransferKind {
    Source,
    Catalog,
    Args,
    Result,
    State,
    File,
    Output,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StateOperation {
    Store,
    Load,
    Delete,
    DescribeTool,
    ReadOutput,
    Recall,
    RecentCalls,
    /// `key` is the title, `value` the text.
    ProposePlan,
    /// `key` is the title, `value` the path of a file with the text.
    ProposePlanFile,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TerminalStatus {
    Ok,
    Error,
    TimedOut,
    Cancelled,
    Interrupted,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AbortReason {
    Cancelled,
    Deadline,
    ProtocolFault,
    ResourceLimit,
    ParentFailure,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CallResult {
    pub call_id: u64,
    pub result: Result<Value, SafeError>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SafeError {
    pub kind: RaisedKind,
    pub message: String,
}

/// The catchable Python exception a failed request raises.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RaisedKind {
    Runtime,
    Type,
    Value,
}
