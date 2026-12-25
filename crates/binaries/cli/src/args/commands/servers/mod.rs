//! `hn-code servers ls|set` arguments.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::num::{NonZeroU16, NonZeroU32};

use clap::{Args, Subcommand, ValueEnum};
use client_state::re_exports::ServerAddress;
use client_state::view::QueueOrder;

#[derive(Debug, Subcommand)]
pub(crate) enum ServersCommand {
    /// List the model servers that profiles use.
    Ls,
    /// Change what a model server takes; flags not given keep their value.
    Set(ServersSet),
}

/// Who goes next at a model server.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum OrderArg {
    /// One response finishes before the next starts.
    ToEnd,
    /// A response goes to the back of the queue after each step.
    TakeTurns,
}

impl From<OrderArg> for QueueOrder {
    fn from(arg: OrderArg) -> Self {
        match arg {
            OrderArg::ToEnd => Self::ToEnd,
            OrderArg::TakeTurns => Self::TakeTurns,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct ServersSet {
    /// The server: any address on it, such as a profile's base URL.
    #[arg(value_parser = address)]
    pub(crate) server: ServerAddress,
    /// Requests the server gets at the same time; the others wait in one queue.
    #[arg(long, value_name = "N", conflicts_with = "no_limit")]
    pub(crate) requests_at_once: Option<NonZeroU16>,
    /// Send every request at once.
    #[arg(long)]
    pub(crate) no_limit: bool,
    /// Who goes next.
    #[arg(long, value_enum)]
    pub(crate) order: Option<OrderArg>,
    /// How long a started request may take to the first word, in seconds.
    #[arg(long, value_name = "SECONDS")]
    pub(crate) first_token: Option<NonZeroU32>,
}

impl ServersSet {
    /// Whether any flag asks for a change.
    pub(crate) const fn changes_anything(&self) -> bool {
        self.requests_at_once.is_some()
            || self.no_limit
            || self.order.is_some()
            || self.first_token.is_some()
    }
}

fn address(text: &str) -> Result<ServerAddress, String> {
    ServerAddress::of_url(text).map_err(|error| error.to_string())
}
