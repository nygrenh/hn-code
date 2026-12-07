//! `hn-code devices ls|rename|revoke` and `hn-code invites create|ls|revoke`.
use crate::prelude::*;

use client_present::{device_kind, device_name};

use client_runtime::re_exports::MasterId;
use client_state::re_exports::DeviceId;
use client_state::view::{
    CreatedInvite, DeviceInfoView, Intent, IntentReply, InviteInfoView, Mutation, ReadRequest,
};
use serde_json::{Value, json};

use super::catalog::ask;
use super::{connect, unexpected};
use crate::args::{DeviceArg, DevicesRename, InvitesCreate, InvitesRevoke};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list_devices(
    settings: &Settings,
    wanted: Option<&str>,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::ListDevices(master))
    })
    .await?;
    let IntentReply::Devices(devices) = reply else {
        return Err(unexpected());
    };
    if json {
        let devices: Vec<_> = devices.iter().map(device).collect();
        output::json_line(&json!({ "devices": devices }))?;
    } else {
        let rows: Vec<_> = devices.iter().map(device_text).collect();
        output::lines_or_note(&rows, "No devices yet.")?;
    }
    Ok(Exit::Success)
}

/// # Errors
///
/// [`ErrorKind::Usage`] when no or several devices match; connection and
/// request failures.
pub(crate) async fn rename_device(
    settings: &Settings,
    wanted: Option<&str>,
    args: DevicesRename,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = async {
        let device = find_device(&mut client, master, &args.device).await?;
        let rename = Mutation::RenameDevice {
            master,
            device,
            name: args.name,
        };
        client.request(Intent::Mutate(rename)).await
    }
    .await;
    client.shutdown().await;
    print_device(result?, json)
}

/// Revokes a device. The master refuses its last active device with a
/// `last_device` conflict (exit 12).
///
/// # Errors
///
/// As [`rename_device`].
pub(crate) async fn revoke_device(
    settings: &Settings,
    wanted: Option<&str>,
    args: DeviceArg,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = async {
        let device = find_device(&mut client, master, &args.device).await?;
        let revoke = Mutation::RevokeDevice { master, device };
        client.request(Intent::Mutate(revoke)).await
    }
    .await;
    client.shutdown().await;
    print_device(result?, json)
}

fn print_device(reply: IntentReply, json: bool) -> Result<Exit, Error> {
    let IntentReply::Device(row, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "device": device(&row), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&device_text(&row))?;
    }
    Ok(Exit::Success)
}

/// The device named by `wanted`: its exact name or a prefix of its id.
async fn find_device(
    client: &mut Client,
    master: MasterId,
    wanted: &str,
) -> Result<DeviceId, Error> {
    let reply = client
        .request(Intent::Read(ReadRequest::ListDevices(master)))
        .await?;
    let IntentReply::Devices(devices) = reply else {
        return Err(unexpected());
    };
    pick_device(&devices, wanted)
}

/// Picks one device by exact name or id prefix.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when none or several match.
pub(crate) fn pick_device(devices: &[DeviceInfoView], wanted: &str) -> Result<DeviceId, Error> {
    let matches: Vec<&DeviceInfoView> = devices
        .iter()
        .filter(|row| row.name == wanted || row.id.to_string().starts_with(wanted))
        .collect();
    match matches.as_slice() {
        [row] => Ok(row.id),
        [] => Err(cli_err!(Usage, format!("no device matches {wanted}"))),
        _ => Err(cli_err!(
            Usage,
            format!("several devices match {wanted}; use more of the id")
        )),
    }
}

/// Creates an invite and prints its URI, which holds the code, on stdout only.
///
/// With `--idempotency-key` a rerun returns the same invite while it is open;
/// once it was used, expired or revoked the rerun exits 12 (`invite_consumed`).
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn create_invite(
    settings: &Settings,
    wanted: Option<&str>,
    args: InvitesCreate,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::CreateInvite {
            master,
            label: args.label,
            ttl_s: args.ttl,
        })
    })
    .await?;
    let IntentReply::InviteCreated(created) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(&created_json(&created))?;
    } else {
        output::line(created.link.reveal())?;
    }
    Ok(Exit::Success)
}

fn created_json(created: &CreatedInvite) -> Value {
    json!({
        "invite": {
            "id": created.id.to_string(),
            "master": created.master.to_string(),
            "endpoints": created.endpoints,
            "expires_at": created.expires_at.to_string(),
            "uri": created.link.reveal(),
        }
    })
}

/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list_invites(
    settings: &Settings,
    wanted: Option<&str>,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::ListInvites(master))
    })
    .await?;
    let IntentReply::Invites(invites) = reply else {
        return Err(unexpected());
    };
    if json {
        let invites: Vec<_> = invites.iter().map(invite).collect();
        output::json_line(&json!({ "invites": invites }))?;
    } else {
        let rows: Vec<_> = invites.iter().map(invite_text).collect();
        output::lines_or_note(
            &rows,
            "No open invites. Create one with `hn-code invites create`.",
        )?;
    }
    Ok(Exit::Success)
}

/// Revokes an open invite; a used or expired one is a no-op.
///
/// # Errors
///
/// Connection and request failures; an unknown invite is [`ErrorKind::Rejected`].
pub(crate) async fn revoke_invite(
    settings: &Settings,
    wanted: Option<&str>,
    args: InvitesRevoke,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::RevokeInvite {
            master,
            invite: args.invite,
        })
    })
    .await?;
    let IntentReply::InviteRevoked(invite, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(&json!({
            "revoked": invite.to_string(),
            "replayed": output::replayed(replayed),
        }))?;
    } else {
        output::line(&format!("revoked {invite}"))?;
    }
    Ok(Exit::Success)
}

pub(crate) fn device(row: &DeviceInfoView) -> Value {
    json!({
        "id": row.id.to_string(),
        "name": row.name,
        "kind": row.kind.wire_name(),
        "paired_at": row.paired_at.to_string(),
        "paired_via": row.paired_via.map(|invite| invite.to_string()),
        "last_seen": row.last_seen.to_string(),
        "revoked_at": row.revoked_at.map(|at| at.to_string()),
        "revoked_by": row.revoked_by.map(output::actor),
        "this_device": row.this_device,
    })
}

pub(crate) fn device_text(row: &DeviceInfoView) -> String {
    let mut text = format!(
        "{}  {}  {}  last seen {}",
        row.id,
        device_name(&row.name),
        device_kind(row.kind).headline,
        row.last_seen
    );
    if row.this_device {
        text.push_str("  (this device)");
    }
    if let Some(at) = row.revoked_at {
        text.push_str(&format!("  revoked {at}"));
    }
    text
}

pub(crate) fn invite(row: &InviteInfoView) -> Value {
    json!({
        "id": row.id.to_string(),
        "label": row.label,
        "created_by": output::actor(row.created_by),
        "expires_at": row.expires_at.to_string(),
        "used_at": row.used_at.map(|at| at.to_string()),
        "used_by": row.used_by.map(|device| device.to_string()),
        "attempts_left": row.attempts_left,
    })
}

pub(crate) fn invite_text(row: &InviteInfoView) -> String {
    let state = match (row.used_at, row.used_by) {
        (Some(at), Some(device)) => format!("used {at} by {device}"),
        (Some(at), None) => format!("used {at}"),
        _ => format!("expires {}", row.expires_at),
    };
    let label = if row.label.is_empty() {
        "(no label)"
    } else {
        &row.label
    };
    format!("{}  {label}  {state}", row.id)
}
