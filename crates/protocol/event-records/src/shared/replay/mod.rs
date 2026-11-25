//! Opaque provider reasoning state replayed into a follow-up model call.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::{
    BlobRef, BoundedText,
    check::{Check, CheckMode},
};

/// Media type every replay blob carries.
pub const REPLAY_MEDIA_TYPE: &str = "application/json";

/// A round's replay state: a provider format tag and its JSON body.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ReplayContent {
    /// Non-empty ASCII format tag such as `openrouter.reasoning_details.v1`.
    pub format: BoundedText<64>,
    /// The provider's JSON text.
    pub body: ReplayBody,
}

/// Replay JSON text, inline or as a blob; no preview (the data is opaque). Closed (E7).
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum ReplayBody {
    /// Inline JSON text (rule E13: never re-serialised).
    Inline(BoundedText<16_384>),
    /// JSON stored as a blob of [`REPLAY_MEDIA_TYPE`].
    Blob(BlobRef),
}

impl Check for ReplayContent {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        let tag_ok = !self.format.is_empty()
            && self
                .format
                .as_str()
                .bytes()
                .all(|byte| byte.is_ascii_graphic());
        if !tag_ok {
            return Err(records_err!(
                InvalidField { field: "format" },
                "replay format must be a non-empty printable ascii tag"
            ));
        }
        self.body.check(mode)
    }
}

impl Check for ReplayBody {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Inline(_) => Ok(()),
            Self::Blob(blob) => {
                blob.check(mode)?;
                if blob.media_type.as_str() != REPLAY_MEDIA_TYPE {
                    return Err(records_err!(
                        InvalidField {
                            field: "media_type"
                        },
                        "replay blob must be application/json"
                    ));
                }
                Ok(())
            }
        }
    }
}
