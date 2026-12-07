//! `create-invite`: the master creates an invite and answers with its link.
use crate::prelude::*;

use std::{
    path::Path,
    time::{Duration, Instant},
};

use catalog::{Actor, InviteLabel, InviteTtl};
use master_runtime::{CreateInvite, MasterRuntime};
use observe_base::tracing::warn;

use super::{
    InviteLink, invite_link,
    link::{percent_decode, percent_encode},
    refused, round_trip,
};

/// Answers `create-invite <ttl_s> <label>`; `arguments` is what follows the command.
pub(super) async fn answer(
    arguments: &str,
    runtime: &MasterRuntime,
    endpoints: &[String],
) -> String {
    let (ttl, label) = arguments.split_once(' ').unwrap_or((arguments, ""));
    let Some(command) = invite_command(ttl, label) else {
        return String::from("err invalid request");
    };
    match runtime.create_invite(command, Actor::Master, None).await {
        Ok(outcome) => match invite_link(&outcome.value, endpoints) {
            Some(link) => format!("ok {}", link.as_uri()),
            None => String::from("err invite has no code"),
        },
        Err(error) => {
            warn!(error = %error, "admin invite not created");
            match error.kind() {
                master_runtime::ErrorKind::Catalog {
                    kind: catalog::ErrorKind::LimitExceeded { .. },
                } => String::from("err too many active invites"),
                _ => String::from("err invite not created"),
            }
        }
    }
}

fn invite_command(ttl: &str, label: &str) -> Option<CreateInvite> {
    let seconds: u32 = ttl.parse().ok()?;
    if !(protocol::MIN_INVITE_TTL_S..=protocol::MAX_INVITE_TTL_S).contains(&seconds) {
        return None;
    }
    Some(CreateInvite {
        label: InviteLabel::try_from(percent_decode(label)?.as_str()).ok()?,
        ttl: InviteTtl::try_from(Duration::from_secs(u64::from(seconds))).ok()?,
    })
}

/// Asks a running master for an invite over its admin socket (`hn-code-master invite`).
///
/// # Errors
///
/// [`ErrorKind::Io`] when the socket cannot be reached (no master is running),
/// [`ErrorKind::Timeout`] at `deadline`, [`ErrorKind::Admin`] when the master refused,
/// [`ErrorKind::Invalid`] for a label over 64 bytes, a ttl outside 60..=900 s, or an
/// `admin_socket` path too long for the platform. Nothing is created on error.
///
/// # Cancellation
///
/// Dropping the future closes the socket; an invite the master already created stays
/// open until it expires.
///
/// # Panics
///
/// Never panics.
pub async fn request_invite(
    socket: &Path,
    label: &str,
    ttl: Duration,
    deadline: Instant,
) -> Result<InviteLink, Error> {
    if label.len() > protocol::MAX_NAME {
        return Err(Error::invalid_field("label"));
    }
    let seconds = u32::try_from(ttl.as_secs()).map_err(|_overflow| Error::invalid_field("ttl"))?;
    if !(protocol::MIN_INVITE_TTL_S..=protocol::MAX_INVITE_TTL_S).contains(&seconds) {
        return Err(Error::invalid_field("ttl"));
    }
    let request = format!("create-invite {seconds} {}\n", percent_encode(label));
    let line = round_trip(socket, request, deadline).await?;
    match line.strip_prefix("ok ") {
        Some(uri) if uri.starts_with("hn-code://pair?") => Ok(InviteLink(uri.to_owned())),
        _ => Err(refused(&line)),
    }
}
