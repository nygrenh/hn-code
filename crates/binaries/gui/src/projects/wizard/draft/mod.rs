//! The draft a wizard collects and the progress of its submission.
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId, ProjectId, RuleId, SessionId};
use client_state::view::{
    AllowRule, ApprovalTimeoutChange, IntentId, Mode, Q, RuleMatcher, SessionRuleView, ToolEffect,
};

use crate::projects::ProfileChoice;
use crate::wizard::Flow;

use super::{Job, Kind, Page};

pub(crate) use rule::{EFFECTS, RuleDraft, RuleKind, describe, effect_label};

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

/// A wizard's draft, navigation and submission state.
#[derive(Debug)]
pub(crate) struct Wizard {
    pub(crate) kind: Kind,
    pub(crate) flow: Flow,
    pub(crate) master: Option<MasterId>,
    /// The chosen project, or the one this wizard registered.
    pub(crate) project: Option<Q<ProjectId>>,
    /// The session wizard is adding a project instead of picking one.
    pub(crate) adding: bool,
    pub(crate) folder: String,
    /// `None` follows the folder's name.
    pub(crate) name: Option<String>,
    pub(crate) branch: String,
    pub(crate) profile: Option<ProfileChoice>,
    pub(crate) mode: Mode,
    pub(crate) original_mode: Mode,
    pub(crate) original_profile: Option<ProfileChoice>,
    pub(crate) preset: Preset,
    pub(crate) rules: Vec<AllowRule>,
    pub(crate) rule: RuleDraft,
    pub(crate) wait: Wait,
    pub(crate) wait_text: String,
    pub(crate) title: String,
    /// The model page has the screen; the draft waits behind it.
    pub(crate) away: bool,
    /// Profiles that existed when the draft left for the model page.
    pub(crate) known_profiles: Vec<ProfileId>,
    /// Phases of the submission, parallel to the flow's phase list.
    pub(crate) jobs: Vec<Job>,
    /// The request in flight.
    pub(crate) pending: Option<IntentId>,
    /// The master held the request back because the item changed meanwhile.
    pub(crate) conflict: bool,
    /// A request ended without a known outcome.
    pub(crate) uncertain: bool,
    /// The project this wizard registered.
    pub(crate) registered: Option<Q<ProjectId>>,
    /// The session this wizard created.
    pub(crate) created: Option<Q<SessionId>>,
    /// Sessions of the project before the create was sent.
    pub(crate) known_sessions: Vec<Q<SessionId>>,
    /// The leave question is showing.
    pub(crate) leaving: bool,
    /// The folder check in flight, by number.
    pub(crate) checking: Option<u64>,
    pub(crate) checks: u64,
    /// Why the folder was refused, shown on its field.
    pub(crate) folder_error: Option<String>,
    /// The folder last seen to be a repository on this computer.
    pub(crate) folder_ok: Option<String>,
    /// Why the typed rule cannot be added.
    pub(crate) rule_error: Option<String>,
    /// The read that looks for what an unsure request may have made.
    pub(crate) looking: Option<IntentId>,
    /// The session's live allow-rules, once read.
    pub(crate) existing: Option<Vec<SessionRuleView>>,
    /// The read of those rules in flight.
    pub(crate) rules_read: Option<IntentId>,
    pub(crate) rules_failed: bool,
    /// Existing rules the user marked for removal.
    pub(crate) remove: Vec<RuleId>,
}

impl Wizard {
    pub(crate) fn new(kind: Kind, master: Option<MasterId>) -> Self {
        Self {
            kind,
            flow: Flow::new(&kind.titles()),
            master,
            project: None,
            adding: false,
            folder: String::new(),
            name: None,
            branch: String::new(),
            profile: None,
            mode: Mode::Ask,
            original_mode: Mode::Ask,
            original_profile: None,
            preset: Preset::Ask,
            rules: Vec::new(),
            rule: RuleDraft::default(),
            wait: Wait::Keep,
            wait_text: String::new(),
            title: String::new(),
            away: false,
            known_profiles: Vec::new(),
            jobs: Vec::new(),
            pending: None,
            conflict: false,
            uncertain: false,
            registered: None,
            created: None,
            known_sessions: Vec::new(),
            leaving: false,
            checking: None,
            checks: 0,
            folder_error: None,
            folder_ok: None,
            rule_error: None,
            looking: None,
            existing: None,
            rules_read: None,
            rules_failed: false,
            remove: Vec::new(),
        }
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
        self.name
            .clone()
            .unwrap_or_else(|| super::folder::basename(&self.folder))
    }

    /// The allow-rules the permissions choice stands for.
    pub(crate) fn rules_chosen(&self) -> Vec<AllowRule> {
        let any = |effect| AllowRule {
            tool: "*".into(),
            effect,
            matcher: RuleMatcher::Any,
        };
        match self.preset {
            Preset::Ask => Vec::new(),
            Preset::Reads => vec![any(ToolEffect::ReadWorkspace)],
            Preset::Edits => vec![
                any(ToolEffect::ReadWorkspace),
                any(ToolEffect::WriteWorkspace),
            ],
            Preset::Custom => self.rules.clone(),
        }
    }

    /// The approval wait to send; `None` while the typed seconds are invalid.
    pub(crate) fn wait_change(&self) -> Option<ApprovalTimeoutChange> {
        match self.wait {
            Wait::Keep => Some(ApprovalTimeoutChange::Keep),
            Wait::Never => Some(ApprovalTimeoutChange::Unlimited),
            Wait::Seconds => self
                .wait_text
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|s| (30..=86_400).contains(s))
                .map(ApprovalTimeoutChange::Seconds),
        }
    }

    /// Whether the permissions step changes anything.
    pub(crate) fn policy_changes(&self) -> bool {
        !self.rules_chosen().is_empty() || !self.remove.is_empty() || self.wait != Wait::Keep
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
                .remove
                .iter()
                .copied()
                .filter(|id| have.iter().any(|r| r.id == *id))
                .collect(),
            None => Vec::new(),
        }
    }

    /// Whether a request is in flight.
    pub(crate) const fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether something this wizard created exists on the master.
    pub(crate) const fn partial(&self) -> bool {
        self.registered.is_some() || self.created.is_some()
    }

    /// The first profile added since the draft left for the model page.
    pub(crate) fn newly_added<'a>(
        &self,
        offered: impl IntoIterator<Item = &'a ProfileId>,
    ) -> Option<ProfileId> {
        if !self.away {
            return None;
        }
        offered
            .into_iter()
            .find(|id| !self.known_profiles.contains(id))
            .copied()
    }
}
