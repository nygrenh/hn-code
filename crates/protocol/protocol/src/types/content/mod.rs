//! Shared composite wire types of S3-2 §3.0.
use crate::prelude::*;

use id_base::ProfileId;
use serde::{Deserialize, Serialize};

use crate::types::{
    Archived, Availability, Effects, FailureClass, ItemState, Mode, OpenEnum, ToolEffect,
    WireActor, WireDigest, value::name,
};
use crate::validate::{BoundReason, bound, count, file_name, text};

/// Most bytes of an inline message (`max_inline_text`).
pub const MAX_INLINE_TEXT: usize = 24_576;
/// Most bytes of a message or tool-args preview.
pub const MAX_PREVIEW: usize = 2_048;
/// Most bytes of a media type.
pub const MAX_MEDIA_TYPE: usize = 128;
/// Most bytes of a file name.
pub const MAX_FILE_NAME: usize = 255;
/// Most attachments per message (`max_attachments`).
pub const MAX_ATTACHMENTS: usize = 16;
/// Most bytes of an outcome message.
pub const MAX_OUTCOME_MESSAGE: usize = 512;
/// Most entries in an `argv_prefix` matcher.
pub const MAX_MATCHER_ARGS: usize = 16;
/// Most bytes of a matcher pattern: all `argv_prefix` entries, or the glob.
pub const MAX_MATCHER_TEXT: usize = 512;

/// A reference to a content-addressed blob.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobRefW {
    /// SHA-256 of the content.
    pub digest: WireDigest,
    /// Size in bytes.
    pub size: u64,
    /// Media type, at most 128 bytes.
    pub media_type: String,
}

impl Validate for BlobRefW {
    fn validate(&self) -> Result<(), Error> {
        text("media_type", &self.media_type, 0, MAX_MEDIA_TYPE)
    }
}

/// A named attachment (S4 R-20).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentRefW {
    /// The blob.
    pub blob: BlobRefW,
    /// File name, 1..255 bytes, no `/` or NUL.
    pub name: String,
}

impl Validate for AttachmentRefW {
    fn validate(&self) -> Result<(), Error> {
        self.blob.validate()?;
        file_name("name", &self.name, MAX_FILE_NAME)
    }
}

/// User message content. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum MessageContent {
    /// Markdown up to `max_inline_text` bytes.
    Inline {
        /// Message text.
        markdown: String,
    },
    /// A finished upload or existing session blob.
    Blob {
        /// The blob.
        blob: BlobRefW,
        /// Preview, at most 2 KiB.
        preview: String,
    },
}

impl Validate for MessageContent {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Inline { markdown } => text("markdown", markdown, 0, MAX_INLINE_TEXT),
            Self::Blob { blob, preview } => {
                blob.validate()?;
                text("preview", preview, 0, MAX_PREVIEW)
            }
        }
    }
}

/// Per-turn overrides; `None` means the session default (D5.4).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnOverrides {
    /// Model profile override.
    pub profile: Option<ProfileId>,
    /// Mode override.
    pub mode: Option<Mode>,
}

/// Session flags kept separate from the status.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFlags {
    /// Archive state.
    pub archived: Archived,
    /// Actor availability.
    pub unavailable: Availability,
}

/// A durable outcome attached to a terminal item state (S3-2 §7.2).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeW {
    /// Failure class.
    pub class: FailureClass,
    /// Who stopped or cancelled it.
    pub by: Option<WireActor>,
    /// For interruptions: whether effects may have happened.
    pub effects: Option<Effects>,
    /// Sanitised message, at most 512 bytes.
    pub message: String,
}

impl Validate for OutcomeW {
    fn validate(&self) -> Result<(), Error> {
        text("outcome.message", &self.message, 0, MAX_OUTCOME_MESSAGE)
    }
}

/// A work-item state with its optional durable outcome.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemStateW {
    /// State code.
    pub state: ItemState,
    /// Outcome of a terminal state.
    pub outcome: Option<OutcomeW>,
}

impl Validate for ItemStateW {
    fn validate(&self) -> Result<(), Error> {
        self.outcome.validate()
    }
}

/// Typed view of an allow-rule matcher (`OpenEnum` tags 1-3).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuleMatcher {
    /// Any arguments.
    Any,
    /// Command argv starting with these entries (at most 16, 512 bytes in all).
    ArgvPrefix(Vec<String>),
    /// Paths matching a glob of at most 512 bytes.
    PathGlob(String),
}

impl RuleMatcher {
    /// Tag of [`RuleMatcher::Any`].
    pub const ANY: u16 = 1;
    /// Tag of [`RuleMatcher::ArgvPrefix`].
    pub const ARGV_PREFIX: u16 = 2;
    /// Tag of [`RuleMatcher::PathGlob`].
    pub const PATH_GLOB: u16 = 3;

    /// Decodes a matcher; `Ok(None)` for an unknown tag.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidBody`] when a known tag has a malformed body.
    pub fn from_open(open: &OpenEnum) -> Result<Option<Self>, Error> {
        Ok(Some(match open.tag {
            Self::ANY => {
                open.unpack::<()>()?;
                Self::Any
            }
            Self::ARGV_PREFIX => Self::ArgvPrefix(open.unpack()?),
            Self::PATH_GLOB => Self::PathGlob(open.unpack()?),
            _ => return Ok(None),
        }))
    }

    /// Encodes the matcher.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Encode`] when postcard fails, which these shapes do not.
    pub fn to_open(&self) -> Result<OpenEnum, Error> {
        match self {
            Self::Any => OpenEnum::pack(Self::ANY, &()),
            Self::ArgvPrefix(args) => OpenEnum::pack(Self::ARGV_PREFIX, args),
            Self::PathGlob(glob) => OpenEnum::pack(Self::PATH_GLOB, glob),
        }
    }
}

impl Validate for RuleMatcher {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Any => Ok(()),
            Self::ArgvPrefix(args) => {
                count("matcher", args.len(), 1, MAX_MATCHER_ARGS)?;
                let total: usize = args.iter().map(String::len).sum();
                if total > MAX_MATCHER_TEXT {
                    return Err(bound("matcher", BoundReason::TooLong));
                }
                Ok(())
            }
            Self::PathGlob(glob) => text("matcher", glob, 1, MAX_MATCHER_TEXT),
        }
    }
}

/// Checks a matcher `OpenEnum`: known tags must decode and satisfy bounds.
fn matcher(open: &OpenEnum) -> Result<(), Error> {
    match RuleMatcher::from_open(open) {
        Ok(Some(known)) => known.validate(),
        Ok(None) => open.validate(),
        Err(_error) => Err(bound("matcher", BoundReason::Malformed)),
    }
}

/// A new allow-rule as sent by a client.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowRuleSpecW {
    /// Tool name, at most 64 bytes (`*` = any).
    pub tool: String,
    /// Effect the rule allows.
    pub effect: ToolEffect,
    /// Argument matcher ([`RuleMatcher`]).
    pub matcher: OpenEnum,
    /// The captured environment a process rule holds in; `None` is the baseline.
    pub environment: Option<WireDigest>,
}

impl Validate for AllowRuleSpecW {
    fn validate(&self) -> Result<(), Error> {
        name("tool", &self.tool)?;
        matcher(&self.matcher)
    }
}

/// A stored allow-rule.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowRuleW {
    /// The rule's identity in the session policy.
    pub rule_id: crate::re_exports::RuleId,
    /// Tool name, at most 64 bytes.
    pub tool: String,
    /// Effect the rule allows.
    pub effect: ToolEffect,
    /// Argument matcher ([`RuleMatcher`]).
    pub matcher: OpenEnum,
    /// The captured environment a process rule holds in; `None` is the baseline.
    pub environment: Option<WireDigest>,
}

impl Validate for AllowRuleW {
    fn validate(&self) -> Result<(), Error> {
        name("tool", &self.tool)?;
        matcher(&self.matcher)
    }
}
