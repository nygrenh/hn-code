//! The `set_policy` payload. `hn-code-session` owns how a policy is evaluated.
use crate::prelude::*;

use id_base::{ProfileId, RuleId};
use integrity_base::EnvironmentIdentity;

use crate::{Mode, text::invalid_value};

/// Most rule changes in one `set_policy` item.
const MAX_RULE_CHANGES: usize = 32;
/// Accepted approval timeout range in milliseconds.
const APPROVAL_TIMEOUT_MILLIS: std::ops::RangeInclusive<u64> = 30_000..=86_400_000;

text_enum!(
    /// The effects a tool can declare.
    Effect, "effect" {
        /// Reads the project folder.
        ReadWorkspace = "read_workspace",
        /// Writes the project folder.
        WriteWorkspace = "write_workspace",
        /// Runs a process.
        RunProcess = "run_process",
        /// Uses the network.
        Network = "network",
        /// Touches something outside hn-code's model.
        External = "external",
        /// Delegates to policy-checked native children.
        Delegates = "delegates",
    }
);

bounded_text!(
    /// The tool an allow-rule covers, 1 to 64 bytes; `*` means any tool.
    AllowRuleTool,
    "tool_name",
    1,
    64
);

bounded_text!(
    /// An allow-rule match pattern, 1 to 512 bytes.
    RulePattern,
    "pattern",
    1,
    512
);

/// How an allow-rule matches a call's arguments.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AllowMatcher {
    /// Every call.
    Any,
    /// Commands starting with this argv prefix.
    ArgvPrefix(RulePattern),
    /// Paths matching this glob.
    PathGlob(RulePattern),
}

/// An allow-rule to add. The rule id is minted when the policy is applied.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowRuleSpec {
    /// The tool.
    pub tool: AllowRuleTool,
    /// The allowed effect.
    pub effect: Effect,
    /// The argument matcher.
    pub matcher: AllowMatcher,
    /// The only command environment a process rule matches in; `None` is the baseline.
    pub environment: Option<EnvironmentIdentity>,
}

impl AllowRuleSpec {
    /// Whether the rule can ever change a decision. Reads are always allowed, and
    /// network or external effects need a rule that names the tool. Only a process rule
    /// is bound to an environment.
    pub fn can_apply(&self) -> bool {
        if self.tool.as_str() == "run_script" {
            return false;
        }
        if self.environment.is_some() && self.effect != Effect::RunProcess {
            return false;
        }
        match self.effect {
            Effect::ReadWorkspace | Effect::Delegates => false,
            Effect::Network | Effect::External => self.tool.as_str() != "*",
            Effect::WriteWorkspace | Effect::RunProcess => true,
        }
    }
}

/// One change to the session's allow-rules.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PolicyRuleChange {
    /// Adds a rule.
    Add(AllowRuleSpec),
    /// Removes a live rule.
    Remove(RuleId),
}

/// A change to the default profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileChoice {
    /// Leaves it unchanged.
    Keep,
    /// Clears it.
    Clear,
    /// Sets it.
    Set(ProfileId),
}

/// An approval timeout between 30 seconds and 24 hours.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ApprovalTimeout(u64);

impl ApprovalTimeout {
    /// Validates a timeout in milliseconds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] outside the accepted range.
    pub fn from_millis(millis: u64) -> Result<Self, Error> {
        if APPROVAL_TIMEOUT_MILLIS.contains(&millis) {
            Ok(Self(millis))
        } else {
            Err(invalid_value("approval_timeout"))
        }
    }

    /// Returns the timeout in milliseconds.
    pub const fn as_millis(self) -> u64 {
        self.0
    }
}

/// A change to the session's approval timeout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeoutChoice {
    /// Leaves it unchanged.
    Keep,
    /// Removes it, so approvals wait indefinitely.
    Clear,
    /// Sets it.
    Set(ApprovalTimeout),
}

/// A validated session policy change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetPolicy {
    mode: Option<Mode>,
    default_profile: ProfileChoice,
    approval_timeout: TimeoutChoice,
    rules: Vec<PolicyRuleChange>,
}

impl SetPolicy {
    /// Builds a policy change.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] for more than 32 rule changes, or an added rule
    /// that can never apply (see [`AllowRuleSpec::can_apply`]).
    pub fn new(
        mode: Option<Mode>,
        default_profile: ProfileChoice,
        approval_timeout: TimeoutChoice,
        rules: Vec<PolicyRuleChange>,
    ) -> Result<Self, Error> {
        if rules.len() > MAX_RULE_CHANGES {
            return Err(invalid_value("policy_rules"));
        }
        if rules.iter().any(|change| match change {
            PolicyRuleChange::Add(rule) => !rule.can_apply(),
            PolicyRuleChange::Remove(_) => false,
        }) {
            return Err(invalid_value("policy_rules"));
        }
        Ok(Self {
            mode,
            default_profile,
            approval_timeout,
            rules,
        })
    }

    /// Returns the new mode, if any.
    pub fn mode(&self) -> Option<Mode> {
        self.mode
    }

    /// Returns the default-profile change.
    pub fn default_profile(&self) -> ProfileChoice {
        self.default_profile
    }

    /// Returns the approval-timeout change.
    pub fn approval_timeout(&self) -> TimeoutChoice {
        self.approval_timeout
    }

    /// Returns the rule changes in order.
    pub fn rules(&self) -> &[PolicyRuleChange] {
        &self.rules
    }

    pub(crate) fn text_bytes(&self) -> usize {
        self.rules
            .iter()
            .map(|change| match change {
                PolicyRuleChange::Add(rule) => {
                    let pattern = match &rule.matcher {
                        AllowMatcher::Any => 0,
                        AllowMatcher::ArgvPrefix(pattern) | AllowMatcher::PathGlob(pattern) => {
                            pattern.as_str().len()
                        }
                    };
                    rule.tool.as_str().len() + pattern
                }
                PolicyRuleChange::Remove(_) => 0,
            })
            .sum()
    }
}
