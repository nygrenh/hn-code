//! Keeps keys that were meant for something else away from a question that just appeared.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::re_exports::ApprovalId;

use crate::choice::ChoicePrompt;

/// How long the keyboard must be quiet, once a question is on screen, before keys answer it.
pub const QUIET: Duration = Duration::from_secs(1);

/// Whether the keys of a question answer it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answers {
    /// The keyboard was not quiet for long enough yet.
    Soon,
    /// Every key counts.
    Now,
}

impl Answers {
    /// Marks the key hints that do nothing yet.
    pub(crate) fn mark(self, hint: String) -> String {
        match self {
            Self::Soon => format!("Ready in a moment: {hint}"),
            Self::Now => hint,
        }
    }
}

/// What the keys would answer. When it changes, the wait starts over.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Subject {
    /// `readable` once all that approving needs can be read.
    Approval { id: ApprovalId, readable: bool },
    /// `panel` while an open panel may have the keys.
    Choice { prompt: ChoicePrompt, panel: bool },
}

/// Where keys go until the question takes them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Typing {
    /// Into the text that was being written when the question appeared.
    Kept,
    /// Nowhere; no text was being written.
    Dropped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// Not on screen yet.
    Unseen,
    /// On screen, and no key since.
    Quiet(Instant),
    Open,
}

/// The wait of one question.
#[derive(Clone, Debug)]
pub(crate) struct Hold {
    subject: Subject,
    typing: Typing,
    phase: Phase,
}

impl Hold {
    /// Follows `before` for what is asked now; `typing` is where keys went without a question.
    pub(crate) fn follow(
        before: Option<Self>,
        subject: Option<Subject>,
        typing: Typing,
    ) -> Option<Self> {
        let subject = subject?;
        let typing = match before {
            Some(hold) if hold.subject == subject => return Some(hold),
            // The question before this one had taken the keys.
            Some(hold) if hold.phase == Phase::Open => Typing::Dropped,
            Some(hold) => hold.typing,
            None => typing,
        };
        Some(Self {
            subject,
            typing,
            phase: Phase::Unseen,
        })
    }

    /// The question is on screen since `now`, unless it was before.
    pub(crate) fn seen(&mut self, now: Instant) {
        if self.phase == Phase::Unseen {
            self.phase = Phase::Quiet(now);
        }
    }

    /// The question left the screen.
    pub(crate) fn hide(&mut self) {
        if self.phase == Phase::Open {
            self.typing = Typing::Dropped;
        }
        self.phase = Phase::Unseen;
    }

    /// Whether keys answer at `now`.
    pub(crate) fn answers(&mut self, now: Instant) -> Answers {
        if let Phase::Quiet(since) = self.phase
            && now.saturating_duration_since(since) >= QUIET
        {
            self.phase = Phase::Open;
        }
        match self.phase {
            Phase::Open => Answers::Now,
            Phase::Unseen | Phase::Quiet(_) => Answers::Soon,
        }
    }

    /// Where a key pressed at `now` goes instead, if it does not answer yet. It restarts the wait.
    pub(crate) fn press(&mut self, now: Instant) -> Option<Typing> {
        if self.answers(now) == Answers::Now {
            return None;
        }
        if let Phase::Quiet(since) = &mut self.phase {
            *since = now;
        }
        Some(self.typing)
    }

    /// When the keys will answer if none is pressed before.
    pub(crate) fn opens_at(&self) -> Option<Instant> {
        match self.phase {
            Phase::Quiet(since) => since.checked_add(QUIET),
            Phase::Unseen | Phase::Open => None,
        }
    }
}
