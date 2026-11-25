//! Arguments of history, branch, policy and title subcommands.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand};
use client_state::re_exports::{ItemId, ProfileId, RuleId, SessionId, TurnId};

use super::super::ModeArg;

/// Just a session.
#[derive(Debug, Args)]
pub(crate) struct SessionArg {
    /// The session.
    pub(crate) session: SessionId,
}

/// Per-turn overrides.
#[derive(Debug, Args)]
pub(crate) struct OverrideArgs {
    /// Model profile for this turn.
    #[arg(long)]
    pub(crate) profile: Option<ProfileId>,
    /// Mode for this turn.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<ModeArg>,
}

#[derive(Debug, Args)]
pub(crate) struct RegenerateArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The turn to run again; the last turn of the active branch when omitted.
    #[arg(long)]
    pub(crate) turn: Option<TurnId>,
    #[command(flatten)]
    pub(crate) overrides: OverrideArgs,
    /// Wait for the new turn and print it; the exit code follows its outcome.
    #[arg(long)]
    pub(crate) wait: bool,
}

#[derive(Debug, Args)]
pub(crate) struct EditResendArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The turn whose message is replaced.
    pub(crate) turn: TurnId,
    /// New message text; read from stdin when omitted or `-`.
    pub(crate) text: Option<String>,
    #[command(flatten)]
    pub(crate) overrides: OverrideArgs,
    /// Wait for the new turn and print it; the exit code follows its outcome.
    #[arg(long)]
    pub(crate) wait: bool,
}

#[derive(Debug, Args)]
pub(crate) struct RetryArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The failed, interrupted or stopped item.
    pub(crate) item: ItemId,
    /// Model profile for a retried turn; the original's when neither override is given.
    #[arg(long)]
    pub(crate) profile: Option<ProfileId>,
    /// Mode for a retried turn; the original's when neither override is given.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<ModeArg>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum BranchCommand {
    /// List the turn tree with sibling positions and the active path.
    List(BranchList),
    /// Make the branch through a turn active (its newest leaf).
    Switch(BranchSwitch),
}

#[derive(Debug, Args)]
pub(crate) struct BranchList {
    /// The session.
    pub(crate) session: SessionId,
}

#[derive(Debug, Args)]
pub(crate) struct BranchSwitch {
    /// The session.
    pub(crate) session: SessionId,
    /// A turn on the wanted branch.
    pub(crate) turn: TurnId,
    /// Make exactly this turn the leaf instead of its newest descendant.
    #[arg(long)]
    pub(crate) exact: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum PolicyCommand {
    /// Choose a session and review its settings interactively.
    Setup {
        /// Session to configure; otherwise choose from a list.
        session: Option<SessionId>,
    },
    /// Show the policy and its allow-rules with their ids.
    Show(SessionArg),
    /// Change the policy; queued in the turn lane, so later sends see it.
    Set(PolicySet),
}

#[derive(Debug, Args)]
pub(crate) struct PolicySet {
    /// The session.
    pub(crate) session: SessionId,
    /// New mode.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<ModeArg>,
    /// New default model profile.
    #[arg(long, conflicts_with = "clear_profile")]
    pub(crate) profile: Option<ProfileId>,
    /// Remove the default model profile.
    #[arg(long)]
    pub(crate) clear_profile: bool,
    /// Seconds an approval waits before it times out, 30 to 86400.
    #[arg(
        long,
        value_parser = clap::value_parser!(u32).range(30..=86_400),
        conflicts_with = "no_approval_timeout"
    )]
    pub(crate) approval_timeout: Option<u32>,
    /// Approvals wait indefinitely.
    #[arg(long)]
    pub(crate) no_approval_timeout: bool,
    /// Add an allow-rule `TOOL:EFFECT[:MATCHER]`; repeat for several (at most 16).
    #[arg(long = "allow", value_name = "RULE")]
    pub(crate) allow: Vec<String>,
    /// Remove an allow-rule by id (see `policy show`); repeat for several (at most 16).
    #[arg(long = "remove-rule", value_name = "RULE_ID")]
    pub(crate) remove_rule: Vec<RuleId>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum TitleCommand {
    /// Queue automatic title generation in the background lane.
    Generate(SessionArg),
}
