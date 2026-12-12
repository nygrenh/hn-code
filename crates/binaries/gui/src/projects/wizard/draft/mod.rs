//! The draft a wizard collects and the progress of its submission.
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProjectId, RuleId, SessionId};
use client_state::view::{
    AllowRule, ApprovalTimeoutChange, IntentId, Mode, Q, RuleMatcher, SessionRuleView, ToolEffect,
};

use crate::form::PhaseFailure;
use crate::form::{Binding, Draft, PhaseState, Submission};
use crate::projects::ProfileChoice;
use crate::wizard::Flow;

use super::run::FrozenRequest;
use super::{Job, Kind, Page};

pub(crate) use rule::{EFFECTS, RuleDraft, RuleIssue, RuleKind, describe, effect_label};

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

/// Values shared by the creation wizard and the one-page forms.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Inputs {
    pub(crate) master: Option<MasterId>,
    pub(crate) project: Option<Q<ProjectId>>,
    pub(crate) folder: String,
    pub(crate) name: Option<String>,
    pub(crate) branch: String,
    pub(crate) profile: Option<ProfileChoice>,
    pub(crate) mode: Mode,
    pub(crate) preset: Preset,
    pub(crate) rules: Vec<AllowRule>,
    pub(crate) rule: RuleDraft,
    pub(crate) wait: Wait,
    pub(crate) wait_text: String,
    pub(crate) title: String,
    pub(crate) remove: Vec<RuleId>,
}

/// The mounted project or session draft and its submission.
#[derive(Debug)]
pub(crate) struct Wizard {
    pub(crate) kind: Kind,
    pub(crate) flow: Flow,
    pub(crate) draft: Draft<Inputs>,
    /// A newly created project verified by a qualified child result.
    pub(crate) confirmed_project: Option<Q<ProjectId>>,
    pub(crate) submission: Option<Submission<Job, PhaseFailure>>,
    pub(super) frozen: Option<FrozenRequest>,
    pub(crate) created: Option<Q<SessionId>>,
    pub(super) cleanup: Option<Q<IntentId>>,
    pub(super) cleanup_failed: bool,
    /// The folder check in flight, by number.
    pub(crate) checking: Option<u64>,
    pub(crate) checks: u64,
    /// Why the folder was refused, shown on its field.
    pub(crate) folder_error: Option<super::folder::CheckError>,
    /// The folder last seen to be a repository on this computer.
    pub(crate) folder_ok: Option<String>,
    /// Why the typed rule cannot be added.
    pub(crate) rule_error: Option<RuleIssue>,
    /// The session's live allow-rules, once read.
    pub(crate) existing: Option<Vec<SessionRuleView>>,
    /// The read of those rules in flight.
    pub(crate) rules_read: Option<IntentId>,
    pub(crate) rules_failed: bool,
}

impl Wizard {
    pub(crate) fn new(kind: Kind, master: Option<MasterId>) -> Self {
        let inputs = Inputs {
            master,
            project: None,
            folder: String::new(),
            name: None,
            branch: String::new(),
            profile: None,
            mode: Mode::Ask,
            preset: Preset::Ask,
            rules: Vec::new(),
            rule: RuleDraft::default(),
            wait: Wait::Keep,
            wait_text: String::new(),
            title: String::new(),
            remove: Vec::new(),
        };
        Self {
            kind,
            flow: Flow::new(&kind.titles()),
            draft: Draft::new(inputs.clone(), inputs),
            confirmed_project: None,
            submission: None,
            frozen: None,
            created: None,
            cleanup: None,
            cleanup_failed: false,
            checking: None,
            checks: 0,
            folder_error: None,
            folder_ok: None,
            rule_error: None,
            existing: None,
            rules_read: None,
            rules_failed: false,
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

    pub(crate) fn accept_project(&mut self, project: Q<ProjectId>) {
        if self.kind == Kind::Session && !self.edits_locked() {
            self.select_project(project);
            self.confirmed_project = Some(project);
        }
    }

    pub(super) fn select_project(&mut self, project: Q<ProjectId>) {
        let values = self.inputs_mut();
        if values.master != Some(project.master()) {
            values.profile = None;
        }
        values.master = Some(project.master());
        values.project = Some(project);
    }

    pub(crate) fn accept_profile(&mut self, profile: ProfileChoice) {
        if !self.edits_locked() && self.created.is_none() {
            self.inputs_mut().profile = Some(profile);
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.draft.is_dirty_by(Clone::clone)
    }

    pub(super) fn acknowledge(&mut self) {
        self.draft.acknowledge(self.inputs().clone());
    }

    pub(crate) fn page(&self) -> Page {
        let pages = self.kind.pages();
        pages
            .get(self.flow.current())
            .or(pages.last())
            .copied()
            .unwrap_or(Page::Review)
    }

    /// The project name: typed, or the folder's last part.
    pub(crate) fn name_shown(&self) -> String {
        self.inputs()
            .name
            .clone()
            .unwrap_or_else(|| super::folder::basename(&self.inputs().folder))
    }

    /// The allow-rules the permissions choice stands for.
    pub(crate) fn rules_chosen(&self) -> Vec<AllowRule> {
        let any = |effect| AllowRule {
            tool: "*".into(),
            effect,
            matcher: RuleMatcher::Any,
        };
        match self.inputs().preset {
            Preset::Ask => Vec::new(),
            Preset::Reads => vec![any(ToolEffect::ReadWorkspace)],
            Preset::Edits => vec![
                any(ToolEffect::ReadWorkspace),
                any(ToolEffect::WriteWorkspace),
            ],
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

    /// Whether the permissions step changes anything.
    pub(crate) fn policy_changes(&self) -> bool {
        !self.rules_chosen().is_empty()
            || !self.inputs().remove.is_empty()
            || self.inputs().wait != Wait::Keep
    }

    /// The chosen rules the session does not already have.
    pub(crate) fn rules_missing(&self) -> Vec<AllowRule> {
        let have = self.existing.as_deref().unwrap_or_default();
        let mut out: Vec<AllowRule> = Vec::new();
        for rule in self.rules_chosen() {
            let known = have.iter().any(|r| {
                r.tool == rule.tool
                    && r.effect == rule.effect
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
        self.cleanup.is_some() || self.binding().is_some()
    }

    pub(crate) fn edits_locked(&self) -> bool {
        self.frozen.is_some() || self.checking.is_some()
    }

    pub(crate) const fn partial(&self) -> bool {
        self.created.is_some() || self.confirmed_project.is_some()
    }
}
