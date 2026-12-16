//! Authored output lines, checked against the width bound at compile time.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// A printed line: dim, without sign or cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OutputLine(&'static str);

impl OutputLine {
    /// The widest line that never depends on the measured width.
    pub(crate) const MAX: usize = 20;

    /// Fails to compile when used in a `const` with an over-long line.
    pub(crate) const fn authored(line: &'static str) -> Self {
        let bytes = line.as_bytes();
        let (mut index, mut chars) = (0, 0);
        while index < bytes.len() {
            // Count UTF-8 lead bytes only.
            #[expect(
                clippy::indexing_slicing,
                reason = "index is below len; get is not const"
            )]
            if bytes[index] & 0xc0 != 0x80 {
                chars += 1;
            }
            index += 1;
        }
        assert!(chars > 0 && chars <= Self::MAX, "output line does not fit");
        Self(line)
    }

    pub(crate) const fn get(self) -> &'static str {
        self.0
    }
}

/// Every authored line; an over-long one fails the build.
impl OutputLine {
    pub(crate) const GREAT_POWER: Self = Self::authored("great power…");
    pub(crate) const NOT_IN_SUDOERS: Self = Self::authored("not in sudoers.");
    pub(crate) const INCIDENT: Self = Self::authored("this incident will");
    pub(crate) const REPORTED: Self = Self::authored("be reported.");
    const FAILED: Self = Self::authored("turn failed");
    const TIMED_OUT: Self = Self::authored("timed out");
    const RATE_LIMITED: Self = Self::authored("rate limited");
    const NO_PROVIDER: Self = Self::authored("no provider");
    const KEY_REJECTED: Self = Self::authored("key rejected");
    const CONTEXT_FULL: Self = Self::authored("context too long");
}

/// Why a turn failed, as far as it is known to be true.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Reason {
    /// No class worth naming.
    #[default]
    Unknown,
    /// The provider did not answer in time.
    TimedOut,
    /// The provider limits requests.
    RateLimited,
    /// The provider could not be reached.
    Unavailable,
    /// The provider refused the key.
    KeyRejected,
    /// The conversation is too long.
    ContextFull,
}

impl Reason {
    pub(crate) const fn line(self) -> OutputLine {
        match self {
            Self::Unknown => OutputLine::FAILED,
            Self::TimedOut => OutputLine::TIMED_OUT,
            Self::RateLimited => OutputLine::RATE_LIMITED,
            Self::Unavailable => OutputLine::NO_PROVIDER,
            Self::KeyRejected => OutputLine::KEY_REJECTED,
            Self::ContextFull => OutputLine::CONTEXT_FULL,
        }
    }
}
