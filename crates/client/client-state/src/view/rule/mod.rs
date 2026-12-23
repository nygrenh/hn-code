//! The allow-rules approve-and-remember offers for a tool call.
use crate::prelude::*;

use super::intent::{AllowRule, RuleMatcher};
use super::tool::ToolCallView;

impl ToolCallView {
    /// The rules the master offers for a pending approval, narrowest first.
    pub fn remember_offers(&self) -> Vec<AllowRule> {
        let mut offers = self
            .approval
            .as_ref()
            .filter(|approval| approval.is_pending())
            .map(|approval| approval.remember_scopes.clone())
            .unwrap_or_default();
        offers.sort_by_key(|rule| matches!(rule.matcher, RuleMatcher::Any));
        offers
    }

    /// The narrowest rule the master offers for a pending approval.
    pub fn suggested_rule(&self) -> Option<AllowRule> {
        self.remember_offers().into_iter().next()
    }
}
