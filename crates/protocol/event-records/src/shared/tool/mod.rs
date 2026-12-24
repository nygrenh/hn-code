//! Tool origin and delegated execution summary.
use crate::prelude::*;

use id_base::ToolCallId;
use serde::{Deserialize, Serialize};

use crate::{
    BoundedText, BoundedVec, Effects, ToolStatus,
    check::{Check, CheckMode},
};

/// Reason a model round's never-admitted suffix was discarded.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RoundCutoff {
    Stop,
    Steer,
    PermissionDenied,
    Failure,
    Interrupted,
    Budget,
}

/// Durable disposition of one model round's representable tool intents.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoundAdmission {
    pub admitted: u32,
    pub cutoff: Option<RoundCutoff>,
}

impl Check for RoundAdmission {
    fn check(&self, _: CheckMode) -> Result<(), Error> {
        Ok(())
    }
}

/// The invocation's position in a model round or a delegated parent.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ToolOrigin {
    Model {
        provider_call_id: BoundedText<128>,
        ordinal: u32,
    },
    Script {
        parent: ToolCallId,
        ordinal: u32,
        line_hint: Option<u32>,
    },
}

impl ToolOrigin {
    /// Returns the origin-relative ordinal.
    pub const fn ordinal(&self) -> u32 {
        match self {
            Self::Model { ordinal, .. } | Self::Script { ordinal, .. } => *ordinal,
        }
    }

    /// Returns the parent for a script-origin call.
    pub const fn parent(&self) -> Option<ToolCallId> {
        match self {
            Self::Model { .. } => None,
            Self::Script { parent, .. } => Some(*parent),
        }
    }
}

impl Check for ToolOrigin {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        match self {
            Self::Model {
                provider_call_id, ..
            } => provider_call_id.check(mode),
            Self::Script { .. } => Ok(()),
        }
    }
}

/// Bounded buckets for known native tools and all other calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ChildGroup {
    ReadFile,
    Search,
    Edit,
    Write,
    RunCommand,
    Other,
}

impl ChildGroup {
    /// Returns the bucket owning a tool name.
    pub fn from_name(name: &str) -> Self {
        match name {
            "read_file" => Self::ReadFile,
            // Both look through the project, so they share a counter.
            "search" | "find_files" => Self::Search,
            "edit" => Self::Edit,
            "write" => Self::Write,
            "run_command" => Self::RunCommand,
            _ => Self::Other,
        }
    }

    /// The stable order of group counters in the digest.
    pub const fn index(self) -> usize {
        match self {
            Self::ReadFile => 0,
            Self::Search => 1,
            Self::Edit => 2,
            Self::Write => 3,
            Self::RunCommand => 4,
            Self::Other => 5,
        }
    }
}

/// Exact counters for one group.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChildGroupCounts {
    pub admitted: u32,
    pub started: u32,
    /// Status counters indexed by registered ToolStatus code minus one.
    pub statuses: [u32; 11],
    pub nonzero_exit: u32,
}

/// A child whose outcome needs attention.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotableChild {
    pub id: ToolCallId,
    pub ordinal: u32,
    pub group: ChildGroup,
    pub status: ToolStatus,
    pub exit_code: Option<i32>,
    pub partial_effects: Effects,
}

impl Check for NotableChild {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.status.check(mode)?;
        self.partial_effects.check(mode)
    }
}

/// What a script did with files itself, outside of its children.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileCounts {
    pub files_read: u64,
    pub bytes_read: u64,
    pub listings: u64,
    /// Changes of the scratch folder.
    pub scratch_writes: u64,
    pub scratch_bytes: u64,
}

/// Counts of children admitted by a delegated call.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChildDigest {
    pub total: u32,
    pub started: u32,
    pub ok: u32,
    pub error: u32,
    pub timed_out: u32,
    pub cancelled: u32,
    pub interrupted: u32,
    pub not_permitted: u32,
    pub denied: u32,
    pub approval_timed_out: u32,
    pub workspace_busy: u32,
    pub resource_busy: u32,
    pub environment_changed: u32,
    pub peak_open: u32,
    pub undelivered: u32,
    pub unconsumed_reads: u32,
    pub unreleased_effects: u32,
    pub world_changing_started: bool,
    pub partial_effects: Effects,
    pub groups: [ChildGroupCounts; 6],
    pub notable: BoundedVec<NotableChild, 4>,
    pub notable_omitted: u32,
    pub nonzero_exit: u32,
    pub unreleased_first_names: BoundedVec<BoundedText<64>, 4>,
    pub files: FileCounts,
}

impl ChildDigest {
    /// Returns the counters for a known group.
    pub fn group_mut(&mut self, group: ChildGroup) -> &mut ChildGroupCounts {
        let [read, search, edit, write, command, other] = &mut self.groups;
        match group {
            ChildGroup::ReadFile => read,
            ChildGroup::Search => search,
            ChildGroup::Edit => edit,
            ChildGroup::Write => write,
            ChildGroup::RunCommand => command,
            ChildGroup::Other => other,
        }
    }
}

impl Default for ChildDigest {
    fn default() -> Self {
        Self {
            total: 0,
            started: 0,
            ok: 0,
            error: 0,
            timed_out: 0,
            cancelled: 0,
            interrupted: 0,
            not_permitted: 0,
            denied: 0,
            approval_timed_out: 0,
            workspace_busy: 0,
            resource_busy: 0,
            environment_changed: 0,
            peak_open: 0,
            undelivered: 0,
            unconsumed_reads: 0,
            unreleased_effects: 0,
            world_changing_started: false,
            partial_effects: Effects::None,
            groups: [ChildGroupCounts::default(); 6],
            notable: BoundedVec::empty(),
            notable_omitted: 0,
            nonzero_exit: 0,
            unreleased_first_names: BoundedVec::empty(),
            files: FileCounts::default(),
        }
    }
}

impl ChildDigest {
    /// Validates count coherence for an active or completed parent.
    pub fn counts_consistent(&self, open_children: u32) -> bool {
        let sum: u64 = [
            self.ok,
            self.error,
            self.timed_out,
            self.cancelled,
            self.interrupted,
            self.not_permitted,
            self.denied,
            self.approval_timed_out,
            self.workspace_busy,
            self.resource_busy,
            self.environment_changed,
        ]
        .into_iter()
        .map(u64::from)
        .sum();
        let counts = [
            self.ok,
            self.error,
            self.timed_out,
            self.cancelled,
            self.interrupted,
            self.not_permitted,
            self.denied,
            self.approval_timed_out,
            self.workspace_busy,
            self.resource_busy,
            self.environment_changed,
        ];
        let group_total = self
            .groups
            .iter()
            .map(|group| u64::from(group.admitted))
            .sum::<u64>();
        let group_started = self
            .groups
            .iter()
            .map(|group| u64::from(group.started))
            .sum::<u64>();
        let group_nonzero = self
            .groups
            .iter()
            .map(|group| u64::from(group.nonzero_exit))
            .sum::<u64>();
        !(group_total != u64::from(self.total)
            || group_started != u64::from(self.started)
            || group_nonzero != u64::from(self.nonzero_exit)
            || counts.iter().enumerate().any(|(index, count)| {
                self.groups
                    .iter()
                    .map(|group| u64::from(group.statuses.get(index).copied().unwrap_or_default()))
                    .sum::<u64>()
                    != u64::from(*count)
            })
            || self.groups.iter().any(|group| {
                group.started > group.admitted
                    || group.nonzero_exit > group.started
                    || group.statuses.iter().copied().map(u64::from).sum::<u64>()
                        > u64::from(group.admitted)
            })
            || self.unreleased_first_names.len() as u32 > self.unreleased_effects
            || self.notable.len() as u64 + u64::from(self.notable_omitted) > u64::from(self.total)
            || sum + u64::from(open_children) != u64::from(self.total)
            || self.started > self.total
            || self.peak_open > self.total
            || self.peak_open < open_children
            || u64::from(self.undelivered) > sum
            || self.unconsumed_reads > self.total
            || (self.world_changing_started && self.started == 0)
            || (self.partial_effects == Effects::Possible && !self.world_changing_started))
    }
}

impl Check for ChildDigest {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        self.partial_effects.check(mode)?;
        self.notable.check(mode)?;
        self.unreleased_first_names.check(mode)?;
        if !self.counts_consistent(0) {
            return Err(records_err!(
                InvalidField {
                    field: "child_digest"
                },
                "inconsistent child counts"
            ));
        }
        Ok(())
    }
}
