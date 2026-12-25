//! The aggregate's validation state, moved only by [`ProjectionDelta`]s.
use crate::prelude::*;

use std::collections::{BTreeMap, VecDeque};

use id_base::{
    ApprovalId, AttemptId, ContextRootId, ItemId, PlanId, ProjectId, ToolCallId, TurnId,
};
use work_queue::{Mode, Title};

use crate::{
    ApprovalEntry, ApprovalState, MessagePlace, OpenSummary, Policy, ProjectionChange,
    ProjectionDelta, RootSeed, SessionKey, SummaryChoices, TitleOrigin, TitleSource, TurnEnd,
    TurnTree,
};

pub(crate) use running::args_identity;
pub use running::{RunningTurn, ToolPhase, ToolRun};

mod identity_set;
mod restore;
mod running;

/// An event that must come next, in this order, within the same commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FollowUp {
    UserMessage(TurnId),
    BranchSet(TurnId),
    /// The root of a plan the turn starts fresh from.
    PlanRoot {
        turn: TurnId,
        root: ContextRootId,
        plan: PlanId,
    },
    NoProfileFailure(TurnId),
    /// The success of the script that proposed a plan.
    PlanScript(ToolCallId),
}

/// An open workspace action: what validation and recovery need.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OpenAction {
    pub(crate) attempt: AttemptId,
}

/// What the aggregate must know to validate the next event.
///
/// Rebuilding from the chain and restoring from projection rows give equal values.
/// Transcript content stays in the store.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionState {
    key: SessionKey,
    project: Option<ProjectId>,
    head: Option<event_records::EventSeq>,
    title: Title,
    title_origin: TitleOrigin,
    policy: Policy,
    tree: TurnTree,
    running: Option<RunningTurn>,
    approvals: BTreeMap<ApprovalId, ApprovalEntry>,
    seen_approvals: identity_set::IdentitySet,
    seen_tool_ids: identity_set::IdentitySet,
    open_actions: BTreeMap<ItemId, OpenAction>,
    open_summary: Option<OpenSummary>,
    choices: SummaryChoices,
    follow_ups: VecDeque<FollowUp>,
}

impl SessionState {
    /// The state before `SessionCreated`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] only if the empty title stops being valid.
    pub fn empty(key: SessionKey) -> Result<Self, Error> {
        let title = Title::new("").map_err(|source| {
            session_err!(InvalidValue { field: "title" }, "invalid title", source)
        })?;
        Ok(Self {
            key,
            project: None,
            head: None,
            title,
            title_origin: TitleOrigin::None,
            policy: Policy::new(Mode::Ask, None),
            tree: TurnTree::default(),
            running: None,
            approvals: BTreeMap::new(),
            seen_approvals: identity_set::IdentitySet::default(),
            seen_tool_ids: identity_set::IdentitySet::default(),
            open_actions: BTreeMap::new(),
            open_summary: None,
            choices: SummaryChoices::default(),
            follow_ups: VecDeque::new(),
        })
    }

    /// Returns the session and its master.
    pub const fn key(&self) -> SessionKey {
        self.key
    }

    /// Returns the project once created.
    pub const fn project(&self) -> Option<ProjectId> {
        self.project
    }

    /// Returns the last projected sequence.
    pub const fn head_seq(&self) -> Option<event_records::EventSeq> {
        self.head
    }

    /// Returns the title.
    pub const fn title(&self) -> &Title {
        &self.title
    }

    /// Returns who set the title.
    pub const fn title_origin(&self) -> TitleOrigin {
        self.title_origin
    }

    /// Returns the policy.
    pub const fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Returns the turn tree.
    pub const fn tree(&self) -> &TurnTree {
        &self.tree
    }

    /// Returns the running turn.
    pub const fn running(&self) -> Option<&RunningTurn> {
        self.running.as_ref()
    }

    pub(crate) fn approval_seen(&self, id: ApprovalId) -> bool {
        self.seen_approvals.contains(id.as_bytes())
    }

    pub(crate) fn tool_seen(&self, id: ToolCallId) -> bool {
        self.seen_tool_ids.contains(id.as_bytes())
    }

    /// Returns one active approval.
    pub fn approval(&self, approval: ApprovalId) -> Option<&ApprovalEntry> {
        self.approvals.get(&approval)
    }

    /// Returns `true` once every required follow-up has been seen.
    pub fn is_settled(&self) -> bool {
        self.follow_ups.is_empty()
    }

    /// Fails when a required follow-up event is still missing.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] naming the missing follow-up.
    pub fn ensure_settled(&self) -> Result<(), Error> {
        match self.follow_ups.front() {
            None => Ok(()),
            Some(follow_up) => Err(crate::failure::violated(follow_up.rule())),
        }
    }

    pub(crate) fn follow_up(&self) -> Option<FollowUp> {
        self.follow_ups.front().copied()
    }

    pub(crate) fn open_action(&self, item: ItemId) -> Option<OpenAction> {
        self.open_actions.get(&item).copied()
    }

    /// Returns the summary that is being written.
    pub const fn open_summary(&self) -> Option<OpenSummary> {
        self.open_summary
    }

    /// Returns the questions which model writes a summary.
    pub const fn choices(&self) -> &SummaryChoices {
        &self.choices
    }

    /// Applies a validated delta from [`project`](crate::project).
    ///
    /// Infallible: every reference was checked when the delta was projected, and a
    /// change naming something absent has no effect here.
    pub fn apply(&mut self, delta: &ProjectionDelta) {
        for change in delta.changes() {
            self.apply_change(change);
        }
        if let Some(head) = delta.head() {
            self.head = Some(head);
        }
    }

    fn apply_change(&mut self, change: &ProjectionChange) {
        match change {
            ProjectionChange::SessionInitialized(created) => {
                self.project = Some(created.project_id);
                self.policy = Policy::new(created.mode, created.default_profile_id);
            }
            ProjectionChange::TitleChanged { title, source } => {
                self.title = title.clone();
                self.title_origin = match source {
                    TitleSource::Auto => TitleOrigin::Auto,
                    TitleSource::User => TitleOrigin::User,
                };
            }
            ProjectionChange::PolicyChanged {
                mode,
                default_profile_id,
                approval_timeout,
                policy_revision,
            } => self.policy.set_scalars(
                *mode,
                *default_profile_id,
                *approval_timeout,
                *policy_revision,
            ),
            ProjectionChange::RuleAdded(record) => self.policy.add_rule(record.rule.clone()),
            ProjectionChange::RuleRemoved { rule_id, .. } => self.policy.retire_rule(*rule_id),
            ProjectionChange::ActiveLeafChanged { leaf } => {
                self.tree.set_active_leaf(Some(*leaf));
                self.settle(FollowUp::BranchSet(*leaf));
            }
            ProjectionChange::TurnInserted(turn) => {
                self.follow_ups
                    .push_back(FollowUp::UserMessage(turn.turn_id));
                if turn.parent_turn_id != self.tree.active_leaf() {
                    self.follow_ups.push_back(FollowUp::BranchSet(turn.turn_id));
                }
                if let (Some(root), Some(plan)) = (turn.entry.root, turn.plan_id)
                    && self.tree.root(root).is_none()
                {
                    self.follow_ups.push_back(FollowUp::PlanRoot {
                        turn: turn.turn_id,
                        root,
                        plan,
                    });
                }
                if turn.profile_id.is_none() {
                    self.follow_ups
                        .push_back(FollowUp::NoProfileFailure(turn.turn_id));
                }
                self.running = Some(RunningTurn::started(turn));
                self.tree.insert((**turn).clone());
            }
            ProjectionChange::TurnUsage {
                turn_id,
                rounds,
                answered,
                usage,
            } => {
                if let Some(turn) = self.tree.turn_mut(*turn_id) {
                    turn.rounds = *rounds;
                    turn.answered = *answered;
                    turn.usage = *usage;
                }
            }
            ProjectionChange::TurnStartsChanged {
                turn_id,
                entry,
                exit,
            } => {
                if let Some(turn) = self.tree.turn_mut(*turn_id) {
                    turn.entry = *entry;
                    turn.exit = *exit;
                }
            }
            ProjectionChange::SummaryInserted(record) => {
                self.open_summary = Some(OpenSummary {
                    summary_id: record.event.summary_id,
                    item_id: record.event.item_id,
                    place: record.event.place,
                    choice: record.event.choice_id,
                });
            }
            ProjectionChange::SummaryEnded { end, .. } => {
                let used = self.open_summary.take().and_then(|open| open.choice);
                if let Some(choice) = used.filter(|_| end.is_final()) {
                    self.choices.spend(choice);
                }
            }
            ProjectionChange::SummaryChoiceInserted(record) => {
                self.choices.insert((**record).clone());
            }
            ProjectionChange::SummaryChoiceEnded {
                choice_id,
                resolution,
            } => self.choices.resolve(*choice_id, *resolution),
            ProjectionChange::ContextRootInserted(record) => {
                self.tree.insert_root(record.root.head);
                if let RootSeed::Plan(plan) = record.root.seed {
                    self.settle(FollowUp::PlanRoot {
                        turn: record.root.head.place.turn(),
                        root: record.root.head.id,
                        plan,
                    });
                }
            }
            ProjectionChange::PlanInserted(plan) => {
                self.tree.insert_plan(plan.head());
                self.follow_ups
                    .push_back(FollowUp::PlanScript(plan.tool_call_id));
            }
            ProjectionChange::PlanDecisionInserted(record) => {
                self.tree.insert_decision(*record);
            }
            ProjectionChange::TurnEnded(ended) => {
                if let Some(turn) = self.tree.turn_mut(ended.event.turn_id) {
                    ended.write_to(turn);
                }
                self.running = None;
                self.settle(FollowUp::NoProfileFailure(ended.event.turn_id));
            }
            ProjectionChange::MessageInserted(message) => {
                self.tree.insert_message(MessagePlace {
                    message_id: message.message_id,
                    turn_id: message.turn_id,
                    before_round: message.before_round,
                    seq: message.seq,
                });
                self.settle(FollowUp::UserMessage(message.turn_id));
            }
            ProjectionChange::ApprovalInserted(approval) => {
                self.seen_approvals.insert(approval.approval_id.as_bytes());
                self.approvals.insert(
                    approval.approval_id,
                    ApprovalEntry {
                        approval_id: approval.approval_id,
                        item_id: approval.item_id,
                        turn_id: approval.turn_id,
                        tool_call_id: approval.tool_call_id,
                        state: ApprovalState::Pending,
                    },
                );
                if let Some(running) = &mut self.running {
                    running.pending_approval_set(approval.approval_id, approval.requested_seq);
                    if let Some(tool) = running.tools.get_mut(&approval.tool_call_id) {
                        tool.remember_scopes = approval.remember_scopes.clone();
                        tool.approval_id = Some(approval.approval_id);
                    }
                }
            }
            ProjectionChange::ApprovalEnded { event, .. } => {
                if let Some(entry) = self.approvals.get_mut(&event.approval_id) {
                    entry.state = ApprovalState::Resolved(event.resolution);
                }
                if let Some(running) = &mut self.running {
                    running.approval_ended(event);
                }
            }
            ProjectionChange::ToolCallInserted(call) => {
                self.seen_tool_ids.insert(call.tool_call_id.as_bytes());
                if let Some(running) = &mut self.running {
                    running.apply(change);
                }
            }
            ProjectionChange::ToolCallEnded { event, .. } => {
                self.settle(FollowUp::PlanScript(event.tool_call_id));
                if let Some(approval) = self
                    .running
                    .as_ref()
                    .and_then(|run| run.tools().get(&event.tool_call_id))
                    .and_then(|tool| tool.approval_id)
                {
                    self.approvals.remove(&approval);
                }
                if let Some(manifest) = &event.store_manifest
                    && let Some(turn) = self.tree.turn_mut(event.turn_id)
                {
                    turn.store_manifest = Some(manifest.clone());
                }
                if let Some(turn) = self.tree.turn_mut(event.turn_id) {
                    turn.seen_files.update(&event.seen_files);
                }
                if let Some(running) = &mut self.running {
                    running.apply(change);
                }
            }
            ProjectionChange::WorkspaceActionInserted(action) => {
                self.open_actions.insert(
                    action.item_id,
                    OpenAction {
                        attempt: action.attempt_id,
                    },
                );
            }
            ProjectionChange::WorkspaceActionEnded { event, .. } => {
                self.open_actions.remove(&event.item_id);
            }
            other => {
                if let Some(running) = &mut self.running {
                    running.apply(other);
                }
            }
        }
    }

    fn settle(&mut self, follow_up: FollowUp) {
        if self.follow_ups.front() == Some(&follow_up) {
            self.follow_ups.pop_front();
        }
    }
}

impl FollowUp {
    fn rule(self) -> ValidationRule {
        match self {
            Self::UserMessage(_) => ValidationRule::MisplacedUserMessage,
            Self::BranchSet(_) => ValidationRule::BranchStartWithoutActiveBranchSet,
            Self::PlanRoot { .. } => ValidationRule::MissingPlanRoot,
            Self::NoProfileFailure(_) => ValidationRule::NoProfileNotFailed,
            Self::PlanScript(_) => ValidationRule::PlanWithoutScript,
        }
    }

    pub(crate) fn missing(self) -> Error {
        crate::failure::violated(self.rule())
    }
}

pub(crate) fn turn_end_state(end: &TurnEnd) -> crate::TurnState {
    match end {
        TurnEnd::Completed => crate::TurnState::Completed,
        TurnEnd::Stopped { .. } => crate::TurnState::Stopped,
        TurnEnd::Failed { .. } => crate::TurnState::Failed,
        TurnEnd::Interrupted { .. } => crate::TurnState::Interrupted,
        TurnEnd::CutOff { .. } => crate::TurnState::CutOff,
    }
}
