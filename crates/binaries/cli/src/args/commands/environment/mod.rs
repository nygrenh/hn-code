//! `hn-code projects env` and its arguments.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand};
use client_state::re_exports::{EnvironmentIdentity, ProjectId, SourceIdentity};

use super::ProjectArg;

#[derive(Debug, Subcommand)]
pub(crate) enum EnvCommand {
    /// Show what commands use, the newest capture and the last attempt.
    Show(EnvShow),
    /// Choose the dev shell and the files the next capture reads.
    Configure(EnvConfigure),
    /// Show what a capture would read, without running the project's code.
    Inspect(ProjectArg),
    /// Capture an inspected source; this runs the project's Nix code on the master.
    Capture(EnvCapture),
    /// Stop a running capture.
    Cancel(ProjectArg),
    /// Make the project's commands use a capture.
    Activate(EnvActivate),
    /// Go back to the master's own environment and forget the captures.
    Clear(ProjectArg),
}

#[derive(Debug, Args)]
pub(crate) struct EnvShow {
    /// The project.
    pub(crate) project: ProjectId,
    /// List remembered command rules that hold only in another environment.
    #[arg(long)]
    pub(crate) rules: bool,
}

#[derive(Debug, Args)]
pub(crate) struct EnvConfigure {
    /// The project.
    pub(crate) project: ProjectId,
    /// Dev shell of the flake; `default` at first, else unchanged.
    #[arg(long)]
    pub(crate) shell: Option<String>,
    /// A file or folder the dev shell reads, relative to the project folder; repeatable.
    /// Replaces the earlier ones. flake.nix and flake.lock always belong to them.
    #[arg(long, value_name = "PATH")]
    pub(crate) input: Vec<String>,
    /// Use only flake.nix and flake.lock.
    #[arg(long, conflicts_with = "input")]
    pub(crate) no_inputs: bool,
}

#[derive(Debug, Args)]
pub(crate) struct EnvCapture {
    /// The project.
    pub(crate) project: ProjectId,
    /// The source you approve, as `inspect` printed it.
    pub(crate) source: SourceIdentity,
    /// Return once the capture started instead of when it ended.
    #[arg(long)]
    pub(crate) no_wait: bool,
}

#[derive(Debug, Args)]
pub(crate) struct EnvActivate {
    /// The project.
    pub(crate) project: ProjectId,
    /// The capture you approve, as `show` printed it.
    pub(crate) environment: EnvironmentIdentity,
    /// Use it although the project's files changed since the capture.
    #[arg(long)]
    pub(crate) accept_stale: bool,
}
