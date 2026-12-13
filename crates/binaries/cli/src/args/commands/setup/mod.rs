//! Flags of `hn-code setup`: the wizard's data directory and the scripted mode.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::path::PathBuf;

use clap::Args;

use super::super::ModeArg;
use super::{ProviderArg, ReasoningArg};

/// `hn-code setup`; every flag except `--data-dir` needs `--non-interactive`.
#[derive(Clone, Debug, Args)]
pub(crate) struct SetupArgs {
    /// Local master's data directory; defaults to the client config directory's master subdirectory.
    #[arg(long, env = "HN_CODE_DATA_DIR")]
    pub(crate) data_dir: Option<PathBuf>,
    /// Run without a terminal UI: use the flags below, change nothing that already exists.
    #[arg(long)]
    pub(crate) non_interactive: bool,
    /// Use (and start, if needed) the hn-code server on this computer.
    #[arg(
        long,
        requires = "non_interactive",
        conflicts_with = "master_link_stdin"
    )]
    pub(crate) local_master: bool,
    /// Read a connection link for another computer's server from stdin (first line).
    #[arg(long, requires = "non_interactive")]
    pub(crate) master_link_stdin: bool,
    /// Name of this device; defaults to the host name.
    #[arg(long, env = "HN_CODE_DEVICE_NAME", requires = "non_interactive")]
    pub(crate) device_name: Option<String>,
    /// Provider of the model profile to create.
    #[arg(long, value_enum, requires = "non_interactive")]
    pub(crate) provider: Option<ProviderArg>,
    /// Model id of the profile; local discovery may select it when exactly one is available.
    #[arg(long, requires = "non_interactive")]
    pub(crate) model: Option<String>,
    /// Base URL of an OpenAI-compatible server.
    #[arg(long, requires = "non_interactive")]
    pub(crate) base_url: Option<String>,
    /// Save a context window reported by the local model server.
    #[arg(long, requires = "non_interactive")]
    pub(crate) use_reported_context: bool,
    /// Profile name; defaults to the model id. An existing profile of that name is reused.
    #[arg(long, requires = "non_interactive")]
    pub(crate) profile_name: Option<String>,
    /// Read the API key from stdin (after the connection link, if both are read).
    #[arg(long, requires = "non_interactive")]
    pub(crate) api_key_stdin: bool,
    /// Create the profile without an API key.
    #[arg(long, requires = "non_interactive", conflicts_with = "api_key_stdin")]
    pub(crate) no_api_key: bool,
    /// Reasoning setting of the profile.
    #[arg(long, value_enum, requires = "non_interactive")]
    pub(crate) reasoning: Option<ReasoningArg>,
    /// OpenRouter fallback model; repeat for several.
    #[arg(long = "fallback", value_name = "MODEL", requires = "non_interactive")]
    pub(crate) fallbacks: Vec<String>,
    /// Repository to register as a project; an existing project of that path is reused.
    #[arg(long, requires = "non_interactive")]
    pub(crate) project_path: Option<String>,
    /// Project name; defaults to the folder name.
    #[arg(long, requires = "non_interactive")]
    pub(crate) project_name: Option<String>,
    /// Default branch of the project; detected when omitted.
    #[arg(long, requires = "non_interactive")]
    pub(crate) branch: Option<String>,
    /// Title of the first session; an existing session of that title is reused.
    #[arg(long, requires = "non_interactive")]
    pub(crate) session_title: Option<String>,
    /// Mode of the session.
    #[arg(long, value_enum, requires = "non_interactive")]
    pub(crate) mode: Option<ModeArg>,
}
