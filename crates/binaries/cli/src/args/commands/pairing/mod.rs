//! Arguments of `hn-code masters …`, `hn-code devices …` and `hn-code invites …`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand, ValueEnum};
use client_state::re_exports::InviteId;

#[derive(Debug, Subcommand)]
pub(crate) enum MastersCommand {
    /// Pair with a master. Reads the invite URI, or with `--master-key` the
    /// pairing code, from stdin without echo.
    Add(MastersAdd),
    /// List registered masters without connecting.
    Ls,
    /// Change a registered master's local settings.
    Set(MastersSet),
    /// Forget a master: its registry entry, cached data and this device's key for it.
    Rm(MastersRm),
}

#[derive(Debug, Args)]
pub(crate) struct MastersRm {
    /// The master: a label or a prefix of its id.
    pub(crate) master: String,
    /// Revoke this device on the master first; nothing is forgotten if that fails.
    #[arg(long)]
    pub(crate) revoke: bool,
}

#[derive(Debug, Args)]
pub(crate) struct MastersSet {
    /// The master: a label or a prefix of its id.
    pub(crate) master: String,
    /// Whether commands connect it on start; off connects only when a command needs it.
    #[arg(long, value_enum)]
    pub(crate) auto_connect: Switch,
}

/// `on` or `off`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum Switch {
    On,
    Off,
}

#[derive(Debug, Args)]
pub(crate) struct MastersAdd {
    /// Local label for the master.
    #[arg(long)]
    pub(crate) label: Option<String>,
    /// Name this device registers under.
    #[arg(long, env = "HN_CODE_DEVICE_NAME")]
    pub(crate) device_name: Option<String>,
    /// The master's static key (64 hex digits), instead of an invite URI.
    #[arg(long, requires_all = ["endpoint", "invite_id"])]
    pub(crate) master_key: Option<String>,
    /// Endpoint of the master; repeat for several.
    #[arg(long, requires = "master_key")]
    pub(crate) endpoint: Vec<String>,
    /// The invite id.
    #[arg(long, requires = "master_key")]
    pub(crate) invite_id: Option<InviteId>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DevicesCommand {
    /// List the devices paired with the master, revoked ones included.
    Ls,
    /// Rename a device.
    Rename(DevicesRename),
    /// Revoke a device; the master refuses to revoke its last active device.
    Revoke(DeviceArg),
}

#[derive(Debug, Args)]
pub(crate) struct DeviceArg {
    /// The device: its name or a prefix of its id.
    pub(crate) device: String,
}

#[derive(Debug, Args)]
pub(crate) struct DevicesRename {
    /// The device: its name or a prefix of its id.
    pub(crate) device: String,
    /// The new name.
    pub(crate) name: String,
}

#[derive(Debug, Subcommand)]
pub(crate) enum InvitesCommand {
    /// Guide connecting another device with a single-use invite.
    Setup,
    /// Create a single-use invite and print its `hn-code://pair` URI on stdout.
    Create(InvitesCreate),
    /// List the master's invites, never their codes.
    Ls,
    /// Revoke an open invite.
    Revoke(InvitesRevoke),
}

#[derive(Debug, Args)]
pub(crate) struct InvitesCreate {
    /// Label shown in `hn-code invites ls`.
    #[arg(long, default_value = "")]
    pub(crate) label: String,
    /// Lifetime in seconds.
    #[arg(long, default_value = "600", value_parser = clap::value_parser!(u32).range(60..=900))]
    pub(crate) ttl: u32,
}

#[derive(Debug, Args)]
pub(crate) struct InvitesRevoke {
    /// The invite.
    pub(crate) invite: InviteId,
}
