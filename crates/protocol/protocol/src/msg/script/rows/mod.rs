use crate::prelude::*;

use crate::types::{BlobRefW, Effects, MAX_NAME, MAX_PREVIEW, WireDigest};
use crate::validate::{BoundReason, bound, text, text_list};
use id_base::{ToolCallId, TurnId};
use serde::{Deserialize, Serialize};

/// The durable origin of a call.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ToolOriginW {
    Model {
        provider_call_id: String,
        ordinal: u32,
    },
    Script {
        parent: ToolCallId,
        ordinal: u32,
        line_hint: Option<u32>,
    },
}

impl Validate for ToolOriginW {
    fn validate(&self) -> Result<(), Error> {
        if let Self::Model {
            provider_call_id, ..
        } = self
        {
            text("origin.provider_call_id", provider_call_id, 1, 128)?;
        }
        Ok(())
    }
}

/// The policy subject committed before invocation; the counts say what was left out.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ToolSubjectW {
    Refusal,
    /// A delegated script's short description, for display only.
    Delegated {
        short_description: String,
    },
    Paths {
        paths: Vec<String>,
        omitted: u32,
    },
    Argv {
        words: Vec<String>,
        omitted: u32,
    },
    OpaqueCommand {
        text: String,
        omitted_bytes: u64,
    },
    Other(String),
}

impl Validate for ToolSubjectW {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Paths { paths, .. } => text_list("subject.paths", paths, 0, 4, 512),
            Self::Argv { words, .. } => text_list("subject.argv", words, 0, 8, 128),
            Self::OpaqueCommand { text: command, .. } | Self::Other(command) => {
                text("subject", command, 0, 512)
            }
            Self::Delegated { short_description } => {
                text("subject.short_description", short_description, 0, 200)
            }
            Self::Refusal => Ok(()),
        }
    }
}

open_code!(
    /// Outcome of an admitted tool call.
    ToolStatusW {
        OK = 1 => "ok", ERROR = 2 => "error", TIMED_OUT = 3 => "timed_out",
        CANCELLED = 4 => "cancelled", INTERRUPTED = 5 => "interrupted",
        NOT_PERMITTED = 6 => "not_permitted", DENIED = 7 => "denied",
        APPROVAL_TIMED_OUT = 8 => "approval_timed_out", WORKSPACE_BUSY = 9 => "workspace_busy",
        RESOURCE_BUSY = 10 => "resource_busy", ENVIRONMENT_CHANGED = 11 => "environment_changed",
    }
);

/// Evidence of retained output bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CaptureStateW {
    Complete,
    Capped,
    Incomplete,
    Missing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CaptureLossW {
    Limit,
    Interrupted,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureW {
    pub state: CaptureStateW,
    pub retained_start: u64,
    pub retained_bytes: u64,
    pub total_bytes: Option<u64>,
    pub loss: Option<CaptureLossW>,
    pub inline: Option<String>,
}

impl Validate for CaptureW {
    fn validate(&self) -> Result<(), Error> {
        if let Some(text_value) = &self.inline {
            text("capture.inline", text_value, 0, 4096)?;
        }
        let consistent = self
            .retained_start
            .checked_add(self.retained_bytes)
            .is_some_and(|end| self.total_bytes.is_none_or(|total| end <= total))
            && self
                .inline
                .as_ref()
                .is_none_or(|value| value.len() as u64 == self.retained_bytes)
            && match self.state {
                CaptureStateW::Complete => {
                    self.loss.is_none()
                        && self.retained_start == 0
                        && self.total_bytes == Some(self.retained_bytes)
                }
                CaptureStateW::Capped => self.loss == Some(CaptureLossW::Limit),
                CaptureStateW::Incomplete => self.loss.is_some(),
                CaptureStateW::Missing => {
                    self.loss.is_some() && self.retained_bytes == 0 && self.inline.is_none()
                }
            };
        if !consistent {
            return Err(bound("capture", BoundReason::Malformed));
        }
        Ok(())
    }
}

/// Exact per-tool/status counters in the parent digest.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildGroupCountsW {
    pub admitted: u32,
    pub started: u32,
    pub statuses: [u32; 11],
    pub nonzero_exit: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ChildGroupW {
    ReadFile,
    Search,
    Edit,
    Write,
    RunCommand,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotableChildW {
    pub id: ToolCallId,
    pub ordinal: u32,
    pub group: ChildGroupW,
    pub status: ToolStatusW,
    pub exit_code: Option<i32>,
    pub partial_effects: Effects,
}

/// What a script did with files itself, outside of its children.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileCountsW {
    pub files_read: u64,
    pub bytes_read: u64,
    pub listings: u64,
    /// Changes of the scratch folder.
    pub scratch_writes: u64,
    pub scratch_bytes: u64,
}

/// Summary derived from the durable children of a script.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildDigestW {
    pub total: u32,
    pub started: u32,
    pub statuses: [u32; 11],
    pub peak_open: u32,
    pub undelivered: u32,
    pub unconsumed_reads: u32,
    pub unreleased_effects: u32,
    pub world_changing_started: bool,
    pub partial_effects: Effects,
    pub groups: [ChildGroupCountsW; 6],
    pub notable: Vec<NotableChildW>,
    pub notable_omitted: u32,
    pub nonzero_exit: u32,
    pub unreleased_first_names: Vec<String>,
    pub files: FileCountsW,
}

impl Validate for ChildDigestW {
    fn validate(&self) -> Result<(), Error> {
        let completed = self.statuses.iter().copied().map(u64::from).sum::<u64>();
        let admitted = self
            .groups
            .iter()
            .map(|group| u64::from(group.admitted))
            .sum::<u64>();
        let started = self
            .groups
            .iter()
            .map(|group| u64::from(group.started))
            .sum::<u64>();
        let nonzero = self
            .groups
            .iter()
            .map(|group| u64::from(group.nonzero_exit))
            .sum::<u64>();
        if self.notable.len() > 4
            || completed != u64::from(self.total)
            || admitted != u64::from(self.total)
            || started != u64::from(self.started)
            || nonzero != u64::from(self.nonzero_exit)
            || self
                .groups
                .iter()
                .any(|group| group.started > group.admitted || group.nonzero_exit > group.started)
            || self.statuses.iter().enumerate().any(|(index, count)| {
                self.groups
                    .iter()
                    .map(|group| u64::from(group.statuses.get(index).copied().unwrap_or_default()))
                    .sum::<u64>()
                    != u64::from(*count)
            })
            || self.notable.len() as u64 + u64::from(self.notable_omitted) > u64::from(self.total)
            || self.unreleased_first_names.len() as u64 > u64::from(self.unreleased_effects)
            || self.started > self.total
            || self.peak_open > self.total
            || self.undelivered > self.total
            || self.nonzero_exit > self.started
            || self.notable.iter().any(|entry| entry.ordinal >= self.total)
        {
            return Err(bound("digest", BoundReason::Malformed));
        }
        text_list(
            "digest.unreleased_first_names",
            &self.unreleased_first_names,
            0,
            4,
            MAX_NAME,
        )
    }
}

/// Compact authoritative row for a model script or one admitted child.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptCallW {
    pub call_id: ToolCallId,
    pub turn_id: TurnId,
    pub round: u32,
    pub origin: ToolOriginW,
    pub tool: String,
    pub subject: ToolSubjectW,
    pub args_digest: WireDigest,
    pub args_size: u64,
    pub args_preview: String,
    pub args: Option<BlobRefW>,
    pub started: bool,
    pub status: Option<ToolStatusW>,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub partial_effects: Effects,
    pub capture: Option<CaptureW>,
    pub output: Option<BlobRefW>,
    pub diff: Option<BlobRefW>,
    pub summary: Option<String>,
    pub child_digest: Option<ChildDigestW>,
    pub requested_seq: u64,
}

impl Validate for ScriptCallW {
    fn validate(&self) -> Result<(), Error> {
        self.origin.validate()?;
        self.subject.validate()?;
        text("tool", &self.tool, 1, MAX_NAME)?;
        text("args_preview", &self.args_preview, 0, MAX_PREVIEW)?;
        self.args.validate()?;
        self.output.validate()?;
        self.diff.validate()?;
        self.capture.validate()?;
        self.child_digest.validate()?;
        if let Some(summary) = &self.summary {
            text("summary", summary, 0, 4096)?;
        }
        if self.requested_seq == 0
            || (!self.started && self.exit_code.is_some())
            || (self.status.is_none() && self.child_digest.is_some())
            || (matches!(self.origin, ToolOriginW::Script { .. }) && self.child_digest.is_some())
            || self
                .args
                .as_ref()
                .is_some_and(|blob| blob.digest != self.args_digest || blob.size != self.args_size)
        {
            return Err(bound("row", BoundReason::Malformed));
        }
        Ok(())
    }
}
