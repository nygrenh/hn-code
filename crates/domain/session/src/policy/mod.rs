//! Session policy: mode, allow-rules and the per-call decision (S3-1 §2.10).
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use event_records::{self as records, EffectSet};
use id_base::{ItemId, ProfileId, RuleId};
use integrity_base::EnvironmentIdentity;
use work_queue::{
    ApprovalTimeout, Effect, Mode, PolicyRuleChange, ProfileChoice, SetPolicy, TimeoutChoice,
};

use crate::{IdSource, PolicySet, SessionLimit, convert::effect_to_record, failure::violated};

pub use rule::{AllowRule, ToolArgs, ToolDecision};

mod glob;
mod rule;

/// Most live allow-rules in a session.
pub const MAX_LIVE_RULES: usize = 256;

/// The session's policy: per-session scalars plus live allow-rules.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Policy {
    mode: Mode,
    default_profile: Option<ProfileId>,
    approval_timeout: Option<ApprovalTimeout>,
    rules: BTreeMap<RuleId, AllowRule>,
    retired: BTreeSet<RuleId>,
    revision: u64,
}

impl Policy {
    /// The policy `SessionCreated` establishes, at revision 1.
    pub fn new(mode: Mode, default_profile: Option<ProfileId>) -> Self {
        Self {
            mode,
            default_profile,
            approval_timeout: None,
            rules: BTreeMap::new(),
            retired: BTreeSet::new(),
            revision: 1,
        }
    }

    /// Returns the session mode.
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Returns the default profile.
    pub const fn default_profile(&self) -> Option<ProfileId> {
        self.default_profile
    }

    /// Returns the approval timeout; `None` waits indefinitely.
    pub const fn approval_timeout(&self) -> Option<ApprovalTimeout> {
        self.approval_timeout
    }

    /// Returns the live rules by id.
    pub fn rules(&self) -> impl Iterator<Item = &AllowRule> {
        self.rules.values()
    }

    /// Returns the number of `policy_revision`.
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Decides one effect of a call to `tool` in `mode`, the turn's resolved mode.
    ///
    /// Reads are always allowed. Ask and Plan permit nothing else. Agent needs a
    /// matching rule or an approval.
    pub fn evaluate(
        &self,
        mode: Mode,
        tool: &str,
        effect: Effect,
        args: &ToolArgs<'_>,
    ) -> ToolDecision {
        if effect == Effect::Delegates {
            return if tool == "run_script" {
                ToolDecision::Delegated
            } else {
                ToolDecision::NotPermitted
            };
        }
        if effect == Effect::ReadWorkspace {
            return ToolDecision::AutoAllowed;
        }
        if mode != Mode::Agent {
            return ToolDecision::NotPermitted;
        }
        self.rules
            .values()
            .find(|rule| rule.matches(tool, effect, args))
            .map_or(ToolDecision::NeedsApproval, |rule| {
                ToolDecision::RuleAllowed(rule.id)
            })
    }

    /// Decides a whole call: the most restrictive decision over its effects.
    ///
    /// An unknown effect bit counts as `external`, the safe default for tools whose
    /// effects this build cannot read. A call without effects is allowed. A process rule
    /// also covers the writes of the same call: a command is not sandboxed.
    pub fn evaluate_call(
        &self,
        mode: Mode,
        tool: &str,
        effects: EffectSet,
        args: &ToolArgs<'_>,
    ) -> ToolDecision {
        if effects.contains(records::Effect::Delegates) {
            return if effects == EffectSet::default().with(records::Effect::Delegates)
                && tool == "run_script"
            {
                ToolDecision::Delegated
            } else {
                ToolDecision::NotPermitted
            };
        }
        if effects.bits() == 0 {
            return ToolDecision::NotPermitted;
        }
        let process_rule = effects.contains(effect_to_record(Effect::RunProcess))
            && self
                .evaluate(mode, tool, Effect::RunProcess, args)
                .matched_rule()
                .is_some();
        let mut decisions: Vec<ToolDecision> = Effect::ALL
            .iter()
            .filter(|effect| effects.contains(effect_to_record(**effect)))
            .filter(|effect| !(process_rule && **effect == Effect::WriteWorkspace))
            .map(|effect| self.evaluate(mode, tool, *effect, args))
            .collect();
        if effects.has_unknown_bits() {
            decisions.push(self.evaluate(mode, tool, Effect::External, args));
        }
        let rule = decisions
            .iter()
            .find_map(|decision| decision.matched_rule());
        if decisions.contains(&ToolDecision::NotPermitted) {
            ToolDecision::NotPermitted
        } else if decisions.contains(&ToolDecision::NeedsApproval) {
            ToolDecision::NeedsApproval
        } else {
            rule.map_or(ToolDecision::AutoAllowed, ToolDecision::RuleAllowed)
        }
    }

    /// Decides a whole call from its stored subject, so that a commit, a rebuild and the
    /// engine reach the same decision from the same evidence.
    ///
    /// Stored words are exact, so a prefix rule they cover also matches the full command.
    /// A longer pattern, or a path rule with omitted paths, cannot be checked and needs
    /// an approval. A process rule matches only in the `environment` it was given for.
    pub fn evaluate_subject(
        &self,
        mode: Mode,
        tool: &str,
        effects: EffectSet,
        subject: &records::ToolSubject,
        environment: Option<EnvironmentIdentity>,
    ) -> ToolDecision {
        let argv: Option<Vec<String>> = match subject {
            records::ToolSubject::Argv { words, .. } => {
                Some(words.iter().map(|word| word.as_str().to_owned()).collect())
            }
            _ => None,
        };
        let paths: Vec<String> = match subject {
            records::ToolSubject::Paths { paths, omitted: 0 } => {
                paths.iter().map(|path| path.as_str().to_owned()).collect()
            }
            _ => Vec::new(),
        };
        let args = ToolArgs {
            argv: argv.as_deref(),
            paths: &paths,
            environment,
        };
        self.evaluate_call(mode, tool, effects, &args)
    }

    /// Returns `true` when a tool with `effects` is offered to the model in `mode`.
    pub fn offered(mode: Mode, effects: EffectSet) -> bool {
        effects.bits() != 0
            && (effects == EffectSet::default().with(records::Effect::Delegates)
                || (!effects.contains(records::Effect::Delegates)
                    && (mode == Mode::Agent || effects.bits() & !read_bit() == 0)))
    }

    /// Plans `PolicySet` for a change, minting the ids of added rules.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `RuleNotLive`, [`ErrorKind::LimitExceeded`]
    /// above [`MAX_LIVE_RULES`], and whatever `ids` returns. Nothing changes.
    pub fn plan_set(
        &self,
        item_id: Option<ItemId>,
        change: &SetPolicy,
        ids: &mut dyn IdSource,
    ) -> Result<PolicySet, Error> {
        let mut rules_added = Vec::new();
        let mut rules_removed = Vec::new();
        for rule in change.rules() {
            match rule {
                PolicyRuleChange::Add(spec) => {
                    rules_added.push(AllowRule::mint(ids.rule_id()?, spec));
                }
                PolicyRuleChange::Remove(rule) => rules_removed.push(*rule),
            }
        }
        let event = PolicySet {
            item_id,
            mode: change.mode().unwrap_or(self.mode),
            default_profile_id: match change.default_profile() {
                ProfileChoice::Keep => self.default_profile,
                ProfileChoice::Clear => None,
                ProfileChoice::Set(profile) => Some(profile),
            },
            approval_timeout: match change.approval_timeout() {
                TimeoutChoice::Keep => self.approval_timeout,
                TimeoutChoice::Clear => None,
                TimeoutChoice::Set(timeout) => Some(timeout),
            },
            rules_added,
            rules_removed,
        };
        self.check_set(&event)?;
        Ok(event)
    }

    /// Checks the `PolicySet` row of the validation table.
    pub(crate) fn check_set(&self, event: &PolicySet) -> Result<(), Error> {
        let mut added = BTreeSet::new();
        for rule in &event.rules_added {
            if !rule_spec(rule).can_apply() {
                return Err(violated(ValidationRule::DecisionMismatch));
            }
            if !added.insert(rule.id) || self.is_used(rule.id) {
                return Err(violated(ValidationRule::DuplicateRule));
            }
        }
        let mut removed = BTreeSet::new();
        for rule in &event.rules_removed {
            if !removed.insert(*rule) || !self.rules.contains_key(rule) {
                return Err(violated(ValidationRule::RuleNotLive));
            }
        }
        let live = self.rules.len() + event.rules_added.len() - event.rules_removed.len();
        check_live(live)
    }

    /// Checks the rule count and id of one remembered rule.
    pub(crate) fn check_add(&self, rule: &AllowRule) -> Result<(), Error> {
        if !rule_spec(rule).can_apply() {
            return Err(violated(ValidationRule::DecisionMismatch));
        }
        if self.is_used(rule.id) {
            return Err(violated(ValidationRule::DuplicateRule));
        }
        check_live(self.rules.len() + 1)
    }

    fn is_used(&self, rule: RuleId) -> bool {
        self.rules.contains_key(&rule) || self.retired.contains(&rule)
    }

    pub(crate) fn set_scalars(
        &mut self,
        mode: Mode,
        default_profile: Option<ProfileId>,
        approval_timeout: Option<ApprovalTimeout>,
        revision: u64,
    ) {
        self.mode = mode;
        self.default_profile = default_profile;
        self.approval_timeout = approval_timeout;
        self.revision = revision;
    }

    pub(crate) fn add_rule(&mut self, rule: AllowRule) {
        self.rules.insert(rule.id, rule);
    }

    pub(crate) fn retire_rule(&mut self, rule: RuleId) {
        self.rules.remove(&rule);
        self.retired.insert(rule);
    }
}

fn check_live(live: usize) -> Result<(), Error> {
    if live > MAX_LIVE_RULES {
        return Err(session_err!(
            LimitExceeded {
                limit: SessionLimit::LiveRules
            },
            "too many live allow-rules"
        ));
    }
    Ok(())
}

fn read_bit() -> u32 {
    records::Effect::ReadWorkspace.bit().unwrap_or_default()
}

/// Checks that a master-offered rule scope is supported by the request subject.
pub(crate) fn scope_matches(
    scope: &records::ApprovalScope,
    subject: &records::ToolSubject,
    effects: EffectSet,
) -> bool {
    if !effects.contains(scope.effect)
        || matches!(
            scope.effect,
            records::Effect::ReadWorkspace
                | records::Effect::Delegates
                | records::Effect::Unknown(_)
        )
    {
        return false;
    }
    match (scope.matcher, subject) {
        (records::Matcher::Any, _) => scope.pattern.is_empty(),
        (records::Matcher::ArgvPrefix, records::ToolSubject::Argv { words, .. }) => {
            rule::starts_with(
                scope.pattern.as_str(),
                words.iter().map(records::BoundedText::as_str),
            )
        }
        (records::Matcher::PathGlob, records::ToolSubject::Paths { paths, omitted: 0 }) => {
            !paths.is_empty()
                && !scope.pattern.is_empty()
                && paths
                    .iter()
                    .all(|path| glob::path_matches(scope.pattern.as_str(), path.as_str()))
        }
        _ => false,
    }
}

/// A remembered rule must be one of the immutable offered scopes.
pub(crate) fn remember_matches(tool: &crate::ToolRun, rule: &AllowRule) -> bool {
    if tool.name_digest != integrity_base::BlobDigest::of(rule.tool.as_str().as_bytes()) {
        return false;
    }
    if !rule_spec(rule).can_apply() {
        return false;
    }
    // A process rule holds for the environment the user approved the call in.
    if rule.effect == Effect::RunProcess && rule.environment != tool.environment {
        return false;
    }
    let (matcher, pattern) = match &rule.matcher {
        work_queue::AllowMatcher::Any => (records::Matcher::Any, ""),
        work_queue::AllowMatcher::ArgvPrefix(pattern) => {
            (records::Matcher::ArgvPrefix, pattern.as_str())
        }
        work_queue::AllowMatcher::PathGlob(pattern) => {
            (records::Matcher::PathGlob, pattern.as_str())
        }
    };
    tool.remember_scopes.iter().any(|scope| {
        scope.effect == effect_to_record(rule.effect)
            && scope.matcher == matcher
            && scope.pattern.as_str() == pattern
    })
}

fn rule_spec(rule: &AllowRule) -> work_queue::AllowRuleSpec {
    work_queue::AllowRuleSpec {
        tool: rule.tool.clone(),
        effect: rule.effect,
        matcher: rule.matcher.clone(),
        environment: rule.environment,
    }
}

/// Only a call that runs a process has a command environment.
pub(crate) fn environment_fits(
    environment: Option<EnvironmentIdentity>,
    effects: EffectSet,
) -> bool {
    environment.is_none() || effects.contains(records::Effect::RunProcess)
}
