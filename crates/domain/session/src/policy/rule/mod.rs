//! Allow-rules, what they match, and the decision on one call.
use crate::prelude::*;

use event_records::{self as records, BoundedText, PolicyDecision};
use id_base::RuleId;
use integrity_base::EnvironmentIdentity;
use work_queue::{AllowMatcher, AllowRuleSpec, AllowRuleTool, Effect, RulePattern};

use crate::convert::{effect_from_record, effect_to_record, record_error};

use super::glob;

/// The `AllowRule.tool_name` that covers any tool.
const ANY_TOOL: &str = "*";

/// An allow-rule with its minted id. A passive record over validated values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowRule {
    /// The id, minted when the rule is applied.
    pub id: RuleId,
    /// The tool, or `*`.
    pub tool: AllowRuleTool,
    /// The allowed effect.
    pub effect: Effect,
    /// The argument matcher.
    pub matcher: AllowMatcher,
    /// The only command environment a process rule matches in; `None` is the baseline.
    pub environment: Option<EnvironmentIdentity>,
}

impl AllowRule {
    /// Gives a queued rule spec its id.
    pub fn mint(id: RuleId, spec: &AllowRuleSpec) -> Self {
        Self {
            id,
            tool: spec.tool.clone(),
            effect: spec.effect,
            matcher: spec.matcher.clone(),
            environment: spec.environment,
        }
    }

    pub(super) fn matches(&self, tool: &str, effect: Effect, args: &ToolArgs<'_>) -> bool {
        if self.effect != effect || !(self.tool.as_str() == ANY_TOOL || self.tool.as_str() == tool)
        {
            return false;
        }
        // A command means something else in another environment, whatever its text.
        if effect == Effect::RunProcess && self.environment != args.environment {
            return false;
        }
        match &self.matcher {
            AllowMatcher::Any => true,
            AllowMatcher::ArgvPrefix(pattern) => args
                .argv
                .is_some_and(|argv| starts_with(pattern.as_str(), argv.iter().map(String::as_str))),
            AllowMatcher::PathGlob(pattern) => {
                !args.paths.is_empty()
                    && args
                        .paths
                        .iter()
                        .all(|path| glob::path_matches(pattern.as_str(), path))
            }
        }
    }
}

/// Whether `argv` starts with the pattern's words. A pattern without words matches nothing.
pub(super) fn starts_with<'a>(pattern: &str, mut argv: impl Iterator<Item = &'a str>) -> bool {
    let mut words = pattern.split_whitespace().peekable();
    words.peek().is_some() && words.all(|word| argv.next() == Some(word))
}

impl TryFrom<records::AllowRule> for AllowRule {
    type Error = Error;

    fn try_from(rule: records::AllowRule) -> Result<Self, Error> {
        let invalid =
            |field| move |source| session_err!(InvalidEvent { field }, "invalid rule", source);
        let pattern = || {
            RulePattern::new(rule.pattern.as_str()).map_err(|source: work_queue::Error| {
                session_err!(InvalidEvent { field: "pattern" }, "invalid rule", source)
            })
        };
        let matcher = match rule.matcher {
            records::Matcher::Any if rule.pattern.is_empty() => AllowMatcher::Any,
            records::Matcher::ArgvPrefix => AllowMatcher::ArgvPrefix(pattern()?),
            records::Matcher::PathGlob => AllowMatcher::PathGlob(pattern()?),
            _ => {
                return Err(session_err!(
                    InvalidEvent { field: "matcher" },
                    "unknown or inconsistent rule matcher"
                ));
            }
        };
        Ok(Self {
            id: rule.rule_id,
            tool: AllowRuleTool::new(rule.tool_name.as_str()).map_err(invalid("tool_name"))?,
            effect: effect_from_record(rule.effect)?,
            matcher,
            environment: rule.environment,
        })
    }
}

impl TryFrom<AllowRule> for records::AllowRule {
    type Error = Error;

    fn try_from(rule: AllowRule) -> Result<Self, Error> {
        let (matcher, pattern) = match &rule.matcher {
            AllowMatcher::Any => (records::Matcher::Any, ""),
            AllowMatcher::ArgvPrefix(pattern) => (records::Matcher::ArgvPrefix, pattern.as_str()),
            AllowMatcher::PathGlob(pattern) => (records::Matcher::PathGlob, pattern.as_str()),
        };
        Ok(Self {
            rule_id: rule.id,
            tool_name: BoundedText::new(rule.tool.as_str()).map_err(record_error)?,
            effect: effect_to_record(rule.effect),
            matcher,
            pattern: BoundedText::new(pattern).map_err(record_error)?,
            environment: rule.environment,
        })
    }
}

/// What allow-rules can see of a call. The engine extracts it from the tool's JSON.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ToolArgs<'a> {
    /// The exact argv; `None` when the call has none, or a shell line cannot be split
    /// safely. `ArgvPrefix` never matches `None`.
    pub argv: Option<&'a [String]>,
    /// The folder-relative paths the call touches. `PathGlob` needs every one to match.
    pub paths: &'a [String],
    /// The command environment a process would run in; `None` is the baseline.
    pub environment: Option<EnvironmentIdentity>,
}

/// The policy's decision on one tool call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolDecision {
    /// Allowed by the mode.
    AutoAllowed,
    /// A delegated model call.
    Delegated,
    /// Allowed by a live rule.
    RuleAllowed(RuleId),
    /// Waits for a durable approval.
    NeedsApproval,
    /// Not offered in this mode, or an unknown tool; a call is rejected with `not_permitted`.
    NotPermitted,
}

impl ToolDecision {
    /// Returns the stored decision code.
    pub const fn code(self) -> PolicyDecision {
        match self {
            Self::AutoAllowed => PolicyDecision::AutoAllowed,
            Self::Delegated => PolicyDecision::Delegated,
            Self::RuleAllowed(_) => PolicyDecision::RuleAllowed,
            Self::NeedsApproval => PolicyDecision::NeedsApproval,
            Self::NotPermitted => PolicyDecision::NotPermitted,
        }
    }

    /// Returns the rule that allowed the call.
    pub const fn matched_rule(self) -> Option<RuleId> {
        match self {
            Self::RuleAllowed(rule) => Some(rule),
            _ => None,
        }
    }

    pub(crate) fn from_parts(
        code: PolicyDecision,
        matched_rule: Option<RuleId>,
    ) -> Result<Self, Error> {
        match (code, matched_rule) {
            (PolicyDecision::AutoAllowed, None) => Ok(Self::AutoAllowed),
            (PolicyDecision::Delegated, None) => Ok(Self::Delegated),
            (PolicyDecision::RuleAllowed, Some(rule)) => Ok(Self::RuleAllowed(rule)),
            (PolicyDecision::NeedsApproval, None) => Ok(Self::NeedsApproval),
            (PolicyDecision::NotPermitted, None) => Ok(Self::NotPermitted),
            _ => Err(session_err!(
                InvalidEvent { field: "decision" },
                "unknown decision, or a matched rule without rule_allowed"
            )),
        }
    }
}
