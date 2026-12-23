//! The choice among the rules the master offers to remember.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::AllowRule;

/// One offer picked out of those of a pending approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RuleChoice {
    offers: Vec<AllowRule>,
    picked: usize,
}

impl RuleChoice {
    /// Starts on the narrowest offer; `None` without offers.
    pub(crate) fn new(offers: Vec<AllowRule>) -> Option<Self> {
        (!offers.is_empty()).then_some(Self { offers, picked: 0 })
    }

    pub(crate) fn offers(&self) -> &[AllowRule] {
        &self.offers
    }

    pub(crate) const fn picked(&self) -> usize {
        self.picked
    }

    /// Picks the offer at `index`; one that does not exist changes nothing.
    pub(crate) fn pick(&mut self, index: usize) {
        if index < self.offers.len() {
            self.picked = index;
        }
    }

    /// The rule to send, exactly as offered.
    pub(crate) fn rule(&self) -> Option<&AllowRule> {
        self.offers.get(self.picked)
    }
}
