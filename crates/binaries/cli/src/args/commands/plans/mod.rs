//! Arguments of `hn-code plans`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand, ValueEnum};
use client_present::PlanChoice;
use client_state::re_exports::SessionId;
use id_base::PlanId;

#[derive(Debug, Subcommand)]
pub(crate) enum PlansCommand {
    /// Print a plan and where it stands.
    Show(PlansShow),
    /// Accept a plan and start the work.
    Accept(PlansAccept),
    /// Put a plan aside; it can still be accepted.
    Reject(PlansReject),
}

#[derive(Debug, Args)]
pub(crate) struct PlansShow {
    /// The session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: SessionId,
    /// The plan; without it the newest one of the conversation.
    pub(crate) plan: Option<PlanId>,
}

#[derive(Debug, Args)]
pub(crate) struct PlansAccept {
    /// The session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: SessionId,
    /// The plan, as `plans show` prints it.
    pub(crate) plan: PlanId,
    /// Where the work starts; there is no default.
    #[arg(long, value_enum)]
    pub(crate) start: StartArg,
    /// Something to add for the model.
    #[arg(long, default_value = "", hide_default_value = true)]
    pub(crate) note: String,
}

#[derive(Debug, Args)]
pub(crate) struct PlansReject {
    /// The session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: SessionId,
    /// The plan, as `plans show` prints it.
    pub(crate) plan: PlanId,
}

/// Where the work on a plan starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum StartArg {
    /// In this conversation.
    Here,
    /// With the plan alone; the history stays visible to you.
    Fresh,
}

impl StartArg {
    pub(crate) const fn choice(self) -> PlanChoice {
        match self {
            Self::Here => PlanChoice::Here,
            Self::Fresh => PlanChoice::Fresh,
        }
    }
}
