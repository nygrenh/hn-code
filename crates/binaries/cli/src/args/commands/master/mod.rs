//! Arguments of `hn-code master …`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand};

#[derive(Debug, Subcommand)]
pub(crate) enum MasterCommand {
    /// Start the local master in the background, or report that it runs.
    Start(MasterStart),
    /// Stop the local master and wait until it has exited.
    Stop(MasterTarget),
    /// Show whether the local master runs, and where.
    Status(MasterTarget),
}

#[derive(Debug, Args)]
pub(crate) struct MasterTarget {
    /// Master data directory; defaults to the master's own default directory.
    #[arg(long, env = "HN_CODE_DATA_DIR")]
    pub(crate) data_dir: Option<std::path::PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct MasterStart {
    #[command(flatten)]
    pub(crate) target: MasterTarget,
    /// Also print a single-use pairing link for another client.
    #[arg(long)]
    pub(crate) invite: bool,
}
