//! Head-tagged script history reads and approval argument ranges.
use crate::prelude::*;

use crate::view::{BlobRefView, Effects, ToolStatus};
use event_log::EventHash;
use event_records::{ChildDigest, ToolCapture, ToolOrigin, ToolSubject, re_exports::BlobDigest};
use id_base::{ApprovalId, ToolCallId, TurnId};

/// Continuation within a fixed child prefix.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ChildCursor {
    pub high_water: u32,
    pub next_ordinal: u32,
}

/// Continuation within a fixed script prefix.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ScriptCursor {
    pub high_water: u64,
    pub after: Option<u64>,
}

/// A read page is tagged with the head at which the master derived it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptPageView<C> {
    pub head_seq: u64,
    pub head_hash: EventHash,
    pub total: u32,
    pub rows: Vec<ScriptRowView>,
    pub next: Option<C>,
}

/// One compact script or child row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptRowView {
    pub call_id: ToolCallId,
    pub turn_id: TurnId,
    pub round: u32,
    pub origin: ToolOrigin,
    pub tool: String,
    pub subject: ToolSubject,
    pub args_digest: BlobDigest,
    pub args_size: u64,
    pub args_preview: String,
    pub args: Option<BlobRefView>,
    pub started: bool,
    pub status: Option<ToolStatus>,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub partial_effects: Effects,
    pub capture: Option<ToolCapture>,
    pub output: Option<BlobRefView>,
    pub diff: Option<BlobRefView>,
    pub summary: Option<String>,
    pub child_digest: Option<ChildDigest>,
    pub requested_seq: u64,
}

impl ScriptRowView {
    /// Position under its parent or within its round.
    pub const fn ordinal(&self) -> u32 {
        self.origin.ordinal()
    }

    /// Whether `args_preview` is the whole argument text.
    pub fn args_complete(&self) -> bool {
        u64::try_from(self.args_preview.len()) == Ok(self.args_size)
    }
}

/// A master-derived subject as text; `None` when it names nothing.
///
/// A subject stored in part ends with what was left out.
pub fn subject_text(subject: &ToolSubject) -> Option<String> {
    let (text, omitted, unit) = match subject {
        ToolSubject::Refusal => return None,
        ToolSubject::Delegated { short_description } => {
            let text = short_description.as_str();
            return (!text.is_empty()).then(|| text.to_owned());
        }
        ToolSubject::Paths { paths, omitted } => {
            let paths: Vec<&str> = paths.iter().map(|path| path.as_str()).collect();
            (paths.join(", "), u64::from(*omitted), "path")
        }
        ToolSubject::Argv { words, omitted } => {
            let words: Vec<_> = words.iter().map(|word| quoted(word.as_str())).collect();
            (words.join(" "), u64::from(*omitted), "word")
        }
        ToolSubject::OpaqueCommand {
            text,
            omitted_bytes,
        } => (text.as_str().to_owned(), *omitted_bytes, "byte"),
        ToolSubject::Other(text) => (text.as_str().to_owned(), 0, ""),
    };
    if omitted > 0 {
        let plural = if omitted == 1 { "" } else { "s" };
        let note = format!("\u{2026} (+{omitted} more {unit}{plural})");
        return Some(if text.is_empty() {
            note
        } else {
            format!("{text} {note}")
        });
    }
    (!text.is_empty()).then_some(text)
}

/// Quotes a word that would otherwise read as several.
fn quoted(word: &str) -> std::borrow::Cow<'_, str> {
    if word.is_empty() || word.contains(|c: char| c.is_whitespace() || matches!(c, '\'' | '"')) {
        format!("{word:?}").into()
    } else {
        word.into()
    }
}

/// Whose exact arguments a read is about.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ToolArgsOf {
    /// The call an approval asks about, as the approval recorded it.
    Approval(ApprovalId),
    /// A call.
    Call(ToolCallId),
}

/// One range of exact argument bytes.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolArgsView {
    pub of: ToolArgsOf,
    pub digest: BlobDigest,
    pub offset: u64,
    pub total_size: u64,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for ToolArgsView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolArgsView")
            .field("of", &self.of)
            .field("offset", &self.offset)
            .field("total_size", &self.total_size)
            .field("bytes", &self.data.len())
            .finish()
    }
}

/// Reassembles tool arguments with the existing bounded text verifier.
#[derive(Clone)]
pub struct ToolArgsText {
    of: ToolArgsOf,
    text: crate::view::BlobText,
}

impl std::fmt::Debug for ToolArgsText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolArgsText")
            .field("of", &self.of)
            .finish_non_exhaustive()
    }
}

impl ToolArgsText {
    /// Creates a reader bound to the committed identity and digest.
    ///
    /// # Errors
    ///
    /// Returns an invalid-size or chunk-length error for unsupported bounds.
    pub fn new(
        session: Q<id_base::SessionId>,
        of: ToolArgsOf,
        digest: BlobDigest,
        size: u64,
        chunk_len: u32,
    ) -> Result<Self, Error> {
        let blob = BlobRefView {
            digest,
            size,
            media_type: "application/json".to_owned(),
        };
        Ok(Self {
            of,
            text: crate::view::BlobText::new(session, blob, chunk_len)?,
        })
    }

    /// Requests the first range or verifies an empty argument body.
    ///
    /// # Errors
    ///
    /// Returns an invalid digest error for inconsistent empty arguments.
    pub fn start(&mut self) -> Result<crate::view::BlobTextStep, Error> {
        let step = self.text.start()?;
        Ok(self.args_step(step))
    }

    /// Verifies and consumes a range of these arguments.
    ///
    /// # Errors
    ///
    /// Returns an invalid chunk, digest or UTF-8 error if the range or assembled
    /// bytes are inconsistent. Discard the reader after failure.
    pub fn push(&mut self, chunk: ToolArgsView) -> Result<crate::view::BlobTextStep, Error> {
        if chunk.of != self.of {
            return Err(client_state_err!(
                Invalid { field: "of" },
                "range belongs to another call"
            ));
        }
        let last = chunk.offset.checked_add(chunk.data.len() as u64) == Some(chunk.total_size);
        let step = self.text.push(crate::view::BlobChunkView {
            digest: chunk.digest,
            offset: chunk.offset,
            total_size: chunk.total_size,
            data: chunk.data,
            last,
        })?;
        Ok(self.args_step(step))
    }

    fn args_step(&self, step: crate::view::BlobTextStep) -> crate::view::BlobTextStep {
        use crate::view::{BlobTextStep, ReadRequest};
        match step {
            BlobTextStep::Read(ReadRequest::ReadBlob {
                session,
                offset,
                len,
                ..
            }) => BlobTextStep::Read(ReadRequest::ReadToolArgs {
                session,
                of: self.of,
                offset,
                len,
            }),
            step => step,
        }
    }
}
