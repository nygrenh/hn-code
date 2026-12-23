//! The draft a wizard collects and the progress of its submission.
use crate::prelude::*;

use client_state::re_exports::{EnvironmentIdentity, MasterId, RuleId, SessionId};
use client_state::view::{
    AllowRule, ApprovalTimeoutChange, IntentId, Mode, Q, RuleMatcher, SessionRuleView, ToolEffect,
};

use crate::form::PhaseFailure;
use crate::form::{Binding, Draft, PhaseState, Submission};
use crate::projects::ProfileChoice;

use super::Job;
use super::run::FrozenRequest;

pub(crate) use rule::{
    EFFECTS, RuleDraft, RuleIssue, RuleKind, describe, describe_existing, effect_label,
};

mod rule;

/// How much the session may do without asking.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Preset {
    /// Ask before anything is read, changed or run.
    Ask,
    /// Reading project files needs no question.
    Reads,
    /// Reading and editing project files need no question.
    Edits,
    /// Reading, editing and running commands need no question.
    Commands,
    /// Own rules.
    Custom,
}

/// How long hn-code waits for an approval answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Wait {
    /// The master's default, or the session's current setting.
    Keep,
    /// No limit.
    Never,
    /// A number of seconds, typed by the user.
    Seconds,
}

/// What the settings form edits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Inputs {
    pub(crate) master: Option<MasterId>,
    pub(crate) profile: Option<ProfileChoice>,
    pub(crate) mode: Mode,
    pub(crate) preset: Preset,
    pub(crate) rules: Vec<AllowRule>,
    pub(crate) rule: RuleDraft,
    pub(crate) wait: Wait,
    pub(crate) wait_text: String,
    pub(crate) remove: Vec<RuleId>,
}

/// The mounted settings draft and its submission.
#[derive(Debug)]
pub(crate) struct Wizard {
    pub(crate) session: Q<SessionId>,
    pub(crate) draft: Draft<Inputs>,
    pub(crate) submission: Option<Submission<Job, PhaseFailure>>,
    pub(super) frozen: Option<FrozenRequest>,
    /// Why the typed rule cannot be added.
    pub(crate) rule_error: Option<RuleIssue>,
    /// The session's live allow-rules, once read.
    pub(crate) existing: Option<Vec<SessionRuleView>>,
    /// The read of those rules in flight.
    pub(crate) rules_read: Option<IntentId>,
    pub(crate) rules_failed: bool,
    /// What the project's commands ran in when the form opened; added command rules hold there.
    pub(crate) environment: Option<EnvironmentIdentity>,
}

impl Wizard {
    pub(crate) fn new(session: Q<SessionId>, environment: Option<EnvironmentIdentity>) -> Self {
        let inputs = Inputs {
            master: Some(session.master()),
            profile: None,
            mode: Mode::Ask,
            preset: Preset::Ask,
            rules: Vec::new(),
            rule: RuleDraft::default(),
            wait: Wait::Keep,
            wait_text: String::new(),
            remove: Vec::new(),
        };
        Self {
            session,
            draft: Draft::new(inputs.clone(), inputs),
            submission: None,
            frozen: None,
            rule_error: None,
            existing: None,
            rules_read: None,
            rules_failed: false,
            environment,
        }
    }

    pub(crate) const fn inputs(&self) -> &Inputs {
        self.draft.values()
    }

    pub(crate) const fn inputs_mut(&mut self) -> &mut Inputs {
        self.draft.values_mut()
    }

    pub(crate) const fn master(&self) -> Option<MasterId> {
        self.inputs().master
    }

    pub(crate) fn dirty(&self) -> bool {
        self.draft.is_dirty_by(Clone::clone)
    }

    pub(super) fn acknowledge(&mut self) {
        self.draft.acknowledge(self.inputs().clone());
    }

    /// The allow-rules the permissions choice stands for.
    pub(crate) fn rules_chosen(&self) -> Vec<AllowRule> {
        let any = |effect| AllowRule {
            tool: "*".into(),
            effect,
            matcher: RuleMatcher::Any,
            environment: None,
        };
        match self.inputs().preset {
            Preset::Ask => Vec::new(),
            Preset::Reads => Vec::new(),
            Preset::Edits => vec![any(ToolEffect::WriteWorkspace)],
            Preset::Commands => vec![any(ToolEffect::WriteWorkspace), any(ToolEffect::RunProcess)],
            Preset::Custom => self.inputs().rules.clone(),
        }
    }

    /// The approval wait to send; `None` while the typed seconds are invalid.
    pub(crate) fn wait_change(&self) -> Option<ApprovalTimeoutChange> {
        match self.inputs().wait {
            Wait::Keep => Some(ApprovalTimeoutChange::Keep),
            Wait::Never => Some(ApprovalTimeoutChange::Unlimited),
            Wait::Seconds => self
                .inputs()
                .wait_text
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|s| (30..=86_400).contains(s))
                .map(ApprovalTimeoutChange::Seconds),
        }
    }

    pub(super) fn wait_changed(&self) -> bool {
        self.inputs().wait != self.draft.baseline().wait
            || (self.inputs().wait == Wait::Seconds
                && self.inputs().wait_text.trim().parse::<u32>().ok()
                    != self.draft.baseline().wait_text.trim().parse::<u32>().ok())
    }

    /// The chosen rules the session does not already have.
    pub(crate) fn rules_missing(&self) -> Vec<AllowRule> {
        let have = self.existing.as_deref().unwrap_or_default();
        let mut out: Vec<AllowRule> = Vec::new();
        for mut rule in self.rules_chosen() {
            if rule.effect == ToolEffect::RunProcess {
                rule.environment = self.environment;
            }
            let known = have.iter().any(|r| {
                r.tool == rule.tool
                    && r.effect == rule.effect
                    && r.environment == rule.environment
                    && r.matcher.as_ref() == Some(&rule.matcher)
            });
            if !known && !out.contains(&rule) {
                out.push(rule);
            }
        }
        out
    }

    /// The rules to remove that the session still has.
    pub(crate) fn removals(&self) -> Vec<RuleId> {
        match &self.existing {
            Some(have) => self
                .inputs()
                .remove
                .iter()
                .copied()
                .filter(|id| have.iter().any(|r| r.id == *id))
                .collect(),
            None => Vec::new(),
        }
    }

    pub(super) fn binding(&self) -> Option<Binding> {
        match self.submission.as_ref()?.current()?.1 {
            PhaseState::Waiting { binding, .. } | PhaseState::Uncertain { binding, .. } => {
                Some(*binding)
            }
            _ => None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.binding().is_some()
    }

    pub(crate) fn edits_locked(&self) -> bool {
        self.frozen.is_some()
    }
}
