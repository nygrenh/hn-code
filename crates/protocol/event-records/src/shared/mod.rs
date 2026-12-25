//! Body field types shared by several kinds (S3-3 §4.3).
use crate::prelude::*;

use id_base::{ItemId, RuleId};
use integrity_base::{BlobDigest, EnvironmentIdentity};
use money_base::PicoUsd;
use serde::{Deserialize, Serialize};

use crate::{
    BoundedText, BoundedVec, Effect, FileChange, ItemState, Matcher,
    check::{Check, CheckMode},
};

mod context;
mod cut;
mod invocation;
mod result;
mod seen;
mod tool;
pub use context::{
    ChoiceModel, ChoiceOutcome, ContextSeed, KeptMessage, SummaryFailure, SummarySeed,
};
pub use cut::{OutputLimit, ReplyCut};
pub use invocation::{
    ApprovalScope, CaptureLoss, CaptureState, ToolCapture, ToolDeadline, ToolSubject,
};
pub use names::{AttachmentName, GitRev, MediaType};
pub use replay::{REPLAY_MEDIA_TYPE, ReplayBody, ReplayContent};
pub use result::{
    MAX_INLINE_RESULT_BYTES, MAX_RESULT_BYTES, RESULT_MEDIA_TYPE, ResultContent, ResultField,
    ResultFields, ResultRecords, ResultScalar, ResultValue, ToolResult,
};
pub use seen::{SEEN_FILES_MEDIA_TYPE, SeenFile, SeenFiles, SeenFilesUpdate, SeenVersion};
pub use tool::{
    ChildDigest, ChildGroup, ChildGroupCounts, FileCounts, NotableChild, RoundAdmission,
    RoundCutoff, ToolOrigin,
};

/// Largest blob a [`BlobRef`] may reference, in bytes.
pub const MAX_BLOB_BYTES: u64 = 64 * 1024 * 1024;

/// A reference to a session blob.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct BlobRef {
    /// Content address.
    #[serde(with = "crate::serde_with::blob_digest")]
    pub digest: BlobDigest,
    /// Size in bytes, at most [`MAX_BLOB_BYTES`].
    pub size: u64,
    /// Media type of the content.
    pub media_type: MediaType,
}

/// Message or block content: inline text or a blob with a preview. Closed (E7).
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum Content {
    /// Inline text.
    Inline(BoundedText<24_576>),
    /// Content stored as a blob.
    Blob {
        /// The blob.
        blob: BlobRef,
        /// UTF-8 boundary-safe prefix of the content.
        preview: BoundedText<2048>,
    },
}

/// Tool arguments: the provider's exact JSON text, inline or as a blob. Closed (E7).
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum ArgsContent {
    /// Inline JSON text (rule E13: never re-serialised).
    Inline(BoundedText<16_384>),
    /// Arguments stored as a blob.
    Blob {
        /// The blob.
        blob: BlobRef,
        /// UTF-8 boundary-safe prefix of the JSON text.
        preview: BoundedText<2048>,
    },
}

/// A message attachment.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct AttachmentRef {
    /// The attached blob.
    pub blob: BlobRef,
    /// Display file name.
    pub name: AttachmentName,
}

/// Token usage counters and provider-billed cost.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Input tokens.
    pub input: u64,
    /// Output tokens.
    pub output: u64,
    /// Reasoning tokens.
    pub reasoning: u64,
    /// Cache-read tokens.
    pub cache_read: u64,
    /// Cache-write tokens.
    pub cache_write: u64,
    /// Amount the provider billed, when reported.
    #[serde(with = "crate::serde_with::option_pico_usd")]
    pub cost: Option<PicoUsd>,
    /// Upstream inference cost of a bring-your-own-key call, when reported.
    #[serde(with = "crate::serde_with::option_pico_usd")]
    pub upstream_cost: Option<PicoUsd>,
}

impl Usage {
    /// Adds counters and costs, each capped at its largest value. A cost stays unknown only
    /// while both are.
    #[must_use]
    pub fn saturating_add(self, other: Self) -> Self {
        let cost = |one: Option<PicoUsd>, other: Option<PicoUsd>| match (one, other) {
            (Some(one), Some(other)) => Some(one.saturating_add(other)),
            (one, other) => one.or(other),
        };
        Self {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            reasoning: self.reasoning.saturating_add(other.reasoning),
            cache_read: self.cache_read.saturating_add(other.cache_read),
            cache_write: self.cache_write.saturating_add(other.cache_write),
            cost: cost(self.cost, other.cost),
            upstream_cost: cost(self.upstream_cost, other.upstream_cost),
        }
    }
}

/// A tool allow-rule.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct AllowRule {
    /// Rule id.
    pub rule_id: RuleId,
    /// Tool name, or `*` for any tool.
    pub tool_name: BoundedText<64>,
    /// Effect the rule allows.
    pub effect: Effect,
    /// How `pattern` matches.
    pub matcher: Matcher,
    /// Match pattern; empty exactly when `matcher` is `Any`.
    pub pattern: BoundedText<512>,
    /// The only command environment a process rule matches in; `None` is the baseline.
    #[serde(with = "crate::serde_with::option_environment")]
    pub environment: Option<EnvironmentIdentity>,
}

/// Inline summary of a diff whose full form is a blob.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct DiffSummary {
    /// The full structured diff.
    pub blob: BlobRef,
    /// The first files in path order.
    pub files: BoundedVec<DiffFile, 32>,
    /// Total number of changed files, at least `files.len()`.
    pub files_total: u32,
    /// Inserted lines.
    pub insertions: u32,
    /// Deleted lines.
    pub deletions: u32,
}

/// One file in a [`DiffSummary`].
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct DiffFile {
    /// Path, elided in the middle when longer than the bound.
    pub path: BoundedText<256>,
    /// Kind of change.
    pub change: FileChange,
    /// Inserted lines.
    pub insertions: u32,
    /// Deleted lines.
    pub deletions: u32,
}

/// One item affected by a stop request.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct StopTarget {
    /// The targeted item.
    pub item_id: ItemId,
    /// State before the stop.
    pub prior: ItemState,
    /// State the stop produced (equal to `prior` for terminal items).
    pub result: ItemState,
}

impl Check for BlobRef {
    fn check(&self, _mode: CheckMode) -> Result<(), Error> {
        if self.size > MAX_BLOB_BYTES {
            return Err(records_err!(
                InvalidField { field: "size" },
                "blob size exceeds the blob limit"
            ));
        }
        Ok(())
    }
}

impl Check for Content {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Inline(_) => Ok(()),
            Self::Blob { blob, .. } => blob.check(mode),
        }
    }
}

impl Check for ArgsContent {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Inline(_) => Ok(()),
            Self::Blob { blob, .. } => blob.check(mode),
        }
    }
}

impl Check for AttachmentRef {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.blob.check(mode)
    }
}

impl Check for Usage {
    fn check(&self, _mode: CheckMode) -> Result<(), Error> {
        Ok(())
    }
}

impl Check for AllowRule {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.effect.check(mode)?;
        self.matcher.check(mode)?;
        if self.tool_name.is_empty() {
            return Err(records_err!(
                InvalidField { field: "tool_name" },
                "allow-rule tool name must not be empty"
            ));
        }
        if self.environment.is_some() && self.effect != Effect::RunProcess {
            return Err(records_err!(
                InvalidField {
                    field: "environment"
                },
                "only a process rule is bound to an environment"
            ));
        }
        let pattern_ok = match self.matcher {
            Matcher::Any => self.pattern.is_empty(),
            Matcher::ArgvPrefix | Matcher::PathGlob => !self.pattern.is_empty(),
            Matcher::Unknown(_) => true,
        };
        if !pattern_ok {
            return Err(records_err!(
                InvalidField { field: "pattern" },
                "allow-rule pattern must be empty exactly for the any matcher"
            ));
        }
        Ok(())
    }
}

impl Check for DiffSummary {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.blob.check(mode)?;
        self.files.check(mode)?;
        if u64::from(self.files_total) < self.files.len() as u64 {
            return Err(records_err!(
                InvalidField {
                    field: "files_total"
                },
                "diff file total is smaller than the listed files"
            ));
        }
        Ok(())
    }
}

impl Check for DiffFile {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.change.check(mode)
    }
}

impl Check for StopTarget {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.prior.check(mode)?;
        self.result.check(mode)
    }
}

mod names;
mod replay;
