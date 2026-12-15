//! `hn-code defaults show|set` arguments.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand, ValueEnum};
use client_state::view::Permission;

use crate::args::ModeArg;

#[derive(Debug, Subcommand)]
pub(crate) enum DefaultsCommand {
    /// Show what new sessions start with.
    Show,
    /// Change what new sessions start with; flags not given keep their value.
    Set(DefaultsSet),
}

/// Whether an action asks first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum PermissionArg {
    /// Wait for an approval.
    Ask,
    /// Run without asking.
    Allow,
}

impl From<PermissionArg> for Permission {
    fn from(arg: PermissionArg) -> Self {
        match arg {
            PermissionArg::Ask => Self::Ask,
            PermissionArg::Allow => Self::Allow,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct DefaultsSet {
    /// Mode of a new session.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<ModeArg>,
    /// Model profile of a new session, by name or id.
    #[arg(long, conflicts_with = "clear_profile")]
    pub(crate) profile: Option<String>,
    /// Start new sessions without a default model profile.
    #[arg(long)]
    pub(crate) clear_profile: bool,
    /// Editing project files. Reading never asks.
    #[arg(long, value_enum)]
    pub(crate) edit: Option<PermissionArg>,
    /// Running commands. Commands are not sandboxed.
    #[arg(long, value_enum)]
    pub(crate) commands: Option<PermissionArg>,
}

impl DefaultsSet {
    /// Whether any flag asks for a change.
    pub(crate) const fn changes_anything(&self) -> bool {
        self.mode.is_some()
            || self.profile.is_some()
            || self.clear_profile
            || self.edit.is_some()
            || self.commands.is_some()
    }
}
