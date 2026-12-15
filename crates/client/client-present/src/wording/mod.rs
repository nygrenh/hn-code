//! Structured copy and the actions front ends may offer.
#![expect(
    unused_imports,
    reason = "this module defines the presentation prelude"
)]
use crate::prelude::*;

use std::borrow::Cow;

use client_state::re_exports::{MasterId, ProfileId};

/// Casing for the beginning of a piece of copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Case {
    /// Capitalize the first letter.
    Sentence,
    /// Lowercase the first letter.
    Lower,
}

impl Case {
    /// Changes the leading letter and preserves the remaining text.
    pub fn apply(self, text: &str) -> String {
        let mut chars = text.chars();
        let Some(first) = chars.next() else {
            return String::new();
        };
        let mut result = match self {
            Self::Sentence => first.to_uppercase().collect::<String>(),
            Self::Lower => first.to_lowercase().collect::<String>(),
        };
        result.push_str(chars.as_str());
        result
    }
}

/// A follow-up action. The view decides how to make it available.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextStep {
    /// Replace the provider key for the affected profile, if known.
    ReplaceKey {
        /// The affected profile.
        profile: Option<ProfileId>,
    },
    /// Reestablish the connection to the affected master, if known.
    Reconnect {
        /// The affected master.
        master: Option<MasterId>,
    },
    /// Retry this operation.
    Retry,
    /// Install a compatible app version.
    UpdateApp,
    /// Install a newer master on the computer it runs on.
    UpdateMaster,
    /// Restart the master on this computer so it runs the installed version.
    RestartMaster {
        /// The affected master, if known.
        master: Option<MasterId>,
    },
    /// Select a different model.
    ChooseModel,
    /// Select a profile for this session.
    ChooseProfile,
    /// Review the profile's settings.
    ReviewProfile,
    /// Start a new session.
    NewSession,
    /// Reload the affected resource before making a change.
    Refresh,
    /// Pair this device with the master.
    Pair,
    /// Check the provider account's billing settings.
    ReviewBilling,
    /// Check the workspace before repeating the operation.
    ReviewWorkspace,
}

/// Copy whose main text, explanation and suggested action can be displayed independently.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Wording {
    /// The main text, in sentence case.
    pub headline: Cow<'static, str>,
    /// An optional explanation.
    pub detail: Option<Cow<'static, str>>,
    /// The relevant action, when one is available.
    pub next: Option<NextStep>,
}

impl Wording {
    /// Creates a short label without an explanation or action.
    pub const fn label(headline: &'static str) -> Self {
        Self {
            headline: Cow::Borrowed(headline),
            detail: None,
            next: None,
        }
    }

    /// Adds explanatory text.
    pub fn with_detail(mut self, detail: impl Into<Cow<'static, str>>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Adds a semantic follow-up action.
    pub const fn with_next(mut self, next: NextStep) -> Self {
        self.next = Some(next);
        self
    }

    /// Returns the main text in the front end's casing.
    pub fn headline(&self, case: Case) -> String {
        match case {
            Case::Sentence => self.headline.to_string(),
            Case::Lower => case.apply(&self.headline),
        }
    }
}
