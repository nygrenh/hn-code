use crate::prelude::*;

use std::fmt;

/// Largest [`ToolOutcome::summary`], in bytes.
pub const MAX_TOOL_SUMMARY_BYTES: usize = 4096;

/// Largest [`ToolOutcome::output_preview`], in bytes.
pub const MAX_TOOL_PREVIEW_BYTES: usize = 4096;

/// Largest message of [`ToolStatus::Error`], in bytes.
pub const MAX_TOOL_ERROR_MESSAGE_BYTES: usize = 1024;

/// How a tool execution ended, as the tool saw it.
///
/// `not_permitted`, `denied` and similar statuses come from the engine; they
/// never reach a tool.
#[derive(Clone, Eq, PartialEq)]
pub enum ToolStatus {
    /// The tool did what was asked.
    Ok,
    /// The tool failed; the model sees `message`.
    Error {
        /// Failure text, cut at [`MAX_TOOL_ERROR_MESSAGE_BYTES`].
        message: String,
    },
    /// The tool's deadline expired.
    TimedOut,
    /// The tool was cancelled.
    Cancelled,
}

impl fmt::Debug for ToolStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ok => formatter.write_str("Ok"),
            Self::Error { message } => formatter
                .debug_struct("Error")
                .field("message_bytes", &message.len())
                .finish(),
            Self::TimedOut => formatter.write_str("TimedOut"),
            Self::Cancelled => formatter.write_str("Cancelled"),
        }
    }
}

/// What a tool reports; the actor writes the diff blob and the completion event.
///
/// Text over its bound is cut at a UTF-8 boundary and sets
/// [`Self::truncated`], so building an outcome cannot fail.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolOutcome {
    status: ToolStatus,
    summary: String,
    exit_code: Option<i32>,
    output: Option<BlobRef>,
    output_preview: String,
    diff: Option<(StructuredDiff, DiffSummary)>,
    truncated: bool,
    result: Option<ScriptResult>,
    script_report: Option<crate::ScriptReport>,
}

impl ToolOutcome {
    /// Creates an outcome with `status` and the `summary` the model reads.
    pub fn new(mut status: ToolStatus, summary: impl Into<String>) -> Self {
        let status_truncated = if let ToolStatus::Error { message } = &mut status {
            truncate_utf8(message, MAX_TOOL_ERROR_MESSAGE_BYTES)
        } else {
            false
        };
        let mut summary = summary.into();
        let summary_truncated = truncate_utf8(&mut summary, MAX_TOOL_SUMMARY_BYTES);
        let truncated = status_truncated || summary_truncated;
        Self {
            status,
            summary,
            exit_code: None,
            output: None,
            output_preview: String::new(),
            diff: None,
            truncated,
            result: None,
            script_report: None,
        }
    }

    /// Replaces how the execution ended; the engine uses it when it ends a script.
    #[must_use]
    pub fn with_status(mut self, mut status: ToolStatus) -> Self {
        if let ToolStatus::Error { message } = &mut status {
            self.truncated |= truncate_utf8(message, MAX_TOOL_ERROR_MESSAGE_BYTES);
        }
        self.status = status;
        self
    }

    /// Replaces the text the model reads.
    #[must_use]
    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        let mut summary = summary.into();
        self.truncated |= truncate_utf8(&mut summary, MAX_TOOL_SUMMARY_BYTES);
        self.summary = summary;
        self
    }

    /// Adds a process exit code.
    #[must_use]
    pub const fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.exit_code = Some(exit_code);
        self
    }

    /// Adds full output stored as a blob.
    #[must_use]
    pub fn with_output(mut self, output: BlobRef) -> Self {
        self.output = Some(output);
        self
    }

    /// Adds a preview of the output.
    #[must_use]
    pub fn with_preview(mut self, preview: impl Into<String>) -> Self {
        let mut preview = preview.into();
        self.truncated |= truncate_utf8(&mut preview, MAX_TOOL_PREVIEW_BYTES);
        self.output_preview = preview;
        self
    }

    /// Adds a diff and its computed summary.
    #[must_use]
    pub fn with_diff(mut self, diff: StructuredDiff) -> Self {
        let summary = DiffSummary::of(&diff);
        self.diff = Some((diff, summary));
        self
    }

    /// Marks the output as cut short by the tool itself.
    #[must_use]
    pub const fn with_truncated_output(mut self) -> Self {
        self.truncated = true;
        self
    }

    /// Adds the typed data a script receives; the summary and preview stay the durable record.
    #[must_use]
    pub fn with_result(mut self, result: ScriptResult) -> Self {
        self.result = Some(result);
        self
    }

    /// Adds script adapter delivery and discarded-intent evidence.
    #[must_use]
    pub fn with_script_report(mut self, report: crate::ScriptReport) -> Self {
        self.script_report = Some(report);
        self
    }

    /// Returns the delegated script report, when provided.
    pub const fn script_report(&self) -> Option<&crate::ScriptReport> {
        self.script_report.as_ref()
    }

    /// Returns how the execution ended.
    pub const fn status(&self) -> &ToolStatus {
        &self.status
    }

    /// Returns the text the model reads.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// Returns the process exit code, if any.
    pub const fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    /// Returns the stored full output, if any.
    pub const fn output(&self) -> Option<&BlobRef> {
        self.output.as_ref()
    }

    /// Returns the output preview; empty when there is none.
    pub fn output_preview(&self) -> &str {
        &self.output_preview
    }

    /// Returns the diff with its summary, if any.
    pub fn diff(&self) -> Option<(&StructuredDiff, &DiffSummary)> {
        self.diff.as_ref().map(|(diff, summary)| (diff, summary))
    }

    /// Returns the typed script-facing result, if the tool built one.
    pub const fn result(&self) -> Option<&ScriptResult> {
        self.result.as_ref()
    }

    /// Returns whether any text or output was cut.
    pub const fn truncated(&self) -> bool {
        self.truncated
    }
}

impl fmt::Debug for ToolOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolOutcome")
            .field("status", &self.status)
            .field("summary_bytes", &self.summary.len())
            .field("exit_code", &self.exit_code)
            .field("output", &self.output)
            .field("preview_bytes", &self.output_preview.len())
            .field("has_diff", &self.diff.is_some())
            .field("truncated", &self.truncated)
            .field("result", &self.result)
            .finish()
    }
}

fn truncate_utf8(text: &mut String, max_bytes: usize) -> bool {
    if text.len() <= max_bytes {
        return false;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}
