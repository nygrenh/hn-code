//! Typed invocation, approval scope and capture evidence.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::{
    BoundedText, BoundedVec, Effect, Matcher,
    check::{Check, CheckMode},
};

/// A bounded policy subject derived from the validated invocation.
///
/// Paths and words are stored whole or not at all, in order, up to the first that does
/// not fit; `omitted` counts the rest. A rule that needs an omitted part does not match.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ToolSubject {
    Refusal,
    /// A delegated script's short description, for display only.
    Delegated {
        short_description: BoundedText<200>,
    },
    Paths {
        paths: BoundedVec<BoundedText<512>, 4>,
        omitted: u32,
    },
    Argv {
        words: BoundedVec<BoundedText<128>, 8>,
        omitted: u32,
    },
    /// A shell command without a safe argv: the start of its text, for display only.
    OpaqueCommand {
        text: BoundedText<512>,
        omitted_bytes: u64,
    },
    Other(BoundedText<512>),
}

impl Check for ToolSubject {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Paths { paths, .. } => paths.check(mode),
            Self::Argv { words, .. } => words.check(mode),
            Self::OpaqueCommand { text, .. } | Self::Other(text) => text.check(mode),
            Self::Delegated { short_description } => short_description.check(mode),
            Self::Refusal => Ok(()),
        }
    }
}

/// Which clock bounds the physical invocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ToolDeadline {
    Native,
    TurnBudget,
}

impl Check for ToolDeadline {
    fn check(&self, _: CheckMode) -> Result<(), Error> {
        Ok(())
    }
}

/// Capture completeness at durable close.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaptureState {
    Complete,
    Capped,
    Incomplete,
    Missing,
}

/// Why retained capture does not contain the complete output.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaptureLoss {
    Limit,
    Interrupted,
    Unavailable,
}

/// Raw byte span retained in the output blob or as original inline text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolCapture {
    pub state: CaptureState,
    pub retained_start: u64,
    pub retained_bytes: u64,
    pub total_bytes: Option<u64>,
    pub loss: Option<CaptureLoss>,
    pub inline: Option<BoundedText<4096>>,
}

impl Check for ToolCapture {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.inline.check(mode)?;
        let end = self.retained_start.checked_add(self.retained_bytes);
        let valid = end.is_some_and(|end| self.total_bytes.is_none_or(|total| end <= total))
            && self
                .inline
                .as_ref()
                .is_none_or(|text| text.len() as u64 == self.retained_bytes)
            && match self.state {
                CaptureState::Complete => {
                    self.loss.is_none()
                        && self.retained_start == 0
                        && self.total_bytes == Some(self.retained_bytes)
                }
                CaptureState::Capped => self.loss == Some(CaptureLoss::Limit),
                CaptureState::Incomplete => self.loss.is_some(),
                CaptureState::Missing => {
                    self.loss.is_some() && self.retained_bytes == 0 && self.inline.is_none()
                }
            };
        if !valid {
            return Err(records_err!(
                InvalidField { field: "capture" },
                "inconsistent output capture"
            ));
        }
        Ok(())
    }
}

/// One explicit scope offered by the master for a pending approval.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ApprovalScope {
    pub effect: Effect,
    pub matcher: Matcher,
    pub pattern: BoundedText<512>,
}

impl Check for ApprovalScope {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.effect.check(mode)?;
        self.matcher.check(mode)?;
        self.pattern.check(mode)?;
        if self.effect == Effect::Delegates
            || self.effect == Effect::ReadWorkspace
            || (self.matcher == Matcher::Any) != self.pattern.is_empty()
        {
            return Err(records_err!(
                InvalidField {
                    field: "remember_scope"
                },
                "invalid remember scope"
            ));
        }
        Ok(())
    }
}
