//! `tau masters add|ls|rm`.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_runtime::{ClientHandle, MasterEntry, RuntimeEvent};
use client_state::view::{ClientEvent, DeviceView};
use observe_base::tracing::debug;
use serde_json::json;

use crate::args::{MastersAdd, MastersRm};
use crate::client::{Client, blocking, select};
use crate::config::{Settings, default_device_name};
use crate::invite::InviteInput;
use crate::output;
use crate::registry::FileRegistry;
use crate::secret::read_secret;

/// Pairs with the master an invite names; the invite is read from stdin.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a malformed invite or an already registered
/// master, [`ErrorKind::Pairing`] when the master refuses the invite, and
/// [`ErrorKind::Unreachable`] when it cannot be reached or is not the pinned key.
pub(crate) async fn add(settings: &Settings, args: MastersAdd, json: bool) -> Result<Exit, Error> {
    let input = read_invite(&args).await?;
    let device_name = args.device_name.clone().unwrap_or_else(default_device_name);
    let invite = input.into_invite(args.label.clone(), device_name);
    let entry = MasterEntry::new(
        invite.master_key,
        invite.label.clone(),
        invite.endpoints.clone(),
    );
    let mut client = Client::start(settings).await?;
    let result = pair(&mut client, invite).await;
    client.shutdown().await;
    let device = result?;
    if json {
        output::json_line(&json!({
            "master": output::master(&entry),
            "device": { "id": device.id.to_string(), "name": device.name },
        }))?;
    } else {
        output::line(&format!("paired with {} as {}", entry.label(), device.name))?;
    }
    Ok(Exit::Success)
}

async fn read_invite(args: &MastersAdd) -> Result<InviteInput, Error> {
    match (&args.master_key, args.invite_id) {
        (Some(key), Some(invite_id)) => {
            let code = blocking(|| read_secret("Pairing code: ")).await?;
            InviteInput::from_parts(key, invite_id, args.endpoint.clone(), code.as_str()?)
        }
        _ => {
            let uri = blocking(|| read_secret("Invite URI: ")).await?;
            InviteInput::from_uri(uri.as_str()?)
        }
    }
}

async fn pair(client: &mut Client, invite: client_runtime::Invite) -> Result<DeviceView, Error> {
    debug!(?invite, "pairing");
    let handle: ClientHandle = client.handle().clone();
    let master = handle.add_master(invite).await.map_err(|error| {
        if error.kind() == client_runtime::ErrorKind::AlreadyRegistered {
            cli_err!(Usage, "this master is already registered", error)
        } else {
            Error::runtime(error)
        }
    })?;
    let deadline = client.deadline();
    let mut device = None;
    loop {
        let event = tokio::time::timeout_at(deadline, client.events().next())
            .await
            .map_err(|_elapsed| cli_err!(Unreachable, "pairing did not finish in time"))?
            .ok_or_else(|| cli_err!(Runtime, "the client runtime stopped"))?;
        if let Some(done) = pairing_step(master, event, &mut device)? {
            return Ok(done);
        }
    }
}

/// Advances the pairing wait by one event; `Some` once the credential is stored.
fn pairing_step(
    master: MasterId,
    event: RuntimeEvent,
    device: &mut Option<DeviceView>,
) -> Result<Option<DeviceView>, Error> {
    match event {
        RuntimeEvent::Client(ClientEvent::Paired {
            master: paired,
            device: id,
            device_name,
        }) if paired == master => {
            *device = Some(DeviceView {
                id,
                name: device_name,
            });
        }
        RuntimeEvent::Client(ClientEvent::PairingFailed {
            master: failed,
            failure,
        }) if failed == master => {
            return Err(cli_err!(
                Pairing,
                format!("the master refused the invite: {}", failure.message)
            ));
        }
        RuntimeEvent::Client(ClientEvent::Connection {
            master: changed,
            phase,
        }) if changed == master && phase.is_terminal() => {
            return Err(cli_err!(
                Unreachable,
                format!("the master cannot be used ({phase:?})")
            ));
        }
        RuntimeEvent::WrongMasterKey { master: wrong } if wrong == master => {
            return Err(cli_err!(
                Unreachable,
                "the peer is not the master the invite names"
            ));
        }
        RuntimeEvent::LocalStoreFailed {
            master: failed,
            message,
            ..
        } if failed == master => {
            return Err(cli_err!(
                LocalStore,
                format!("paired, but storing the pairing failed: {message}")
            ));
        }
        RuntimeEvent::CredentialSaved { master: saved } if saved == master => {
            return device
                .take()
                .map(Some)
                .ok_or_else(|| cli_err!(Runtime, "credential stored before pairing finished"));
        }
        _ => {}
    }
    Ok(None)
}

/// Lists the registry without connecting.
///
/// # Errors
///
/// [`ErrorKind::LocalStore`] when the registry cannot be read.
pub(crate) async fn list(settings: &Settings, json: bool) -> Result<Exit, Error> {
    let registry = FileRegistry::new(settings.registry_path());
    let entries = blocking(move || registry.entries()).await?;
    if json {
        let masters: Vec<_> = entries.iter().map(output::master).collect();
        output::json_line(&json!({ "masters": masters }))?;
    } else {
        for entry in &entries {
            output::line(&output::master_text(entry))?;
        }
    }
    Ok(Exit::Success)
}

/// Forgets a master: disconnects it and removes its registry entry and this
/// device's key for it. The master itself is not told; it keeps the device
/// until revoked there.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when no or several masters match, before starting the
/// runtime; [`ErrorKind::LocalStore`] when the entry is still registered after
/// the runtime stopped.
pub(crate) async fn remove(
    settings: &Settings,
    args: MastersRm,
    json: bool,
) -> Result<Exit, Error> {
    let registry = FileRegistry::new(settings.registry_path());
    let entries = blocking(move || registry.entries()).await?;
    let master = select(&entries, Some(&args.master))?;
    let label = entries
        .iter()
        .find(|entry| entry.id() == master)
        .map(|entry| entry.label().to_owned())
        .unwrap_or_default();
    let client = Client::start(settings).await?;
    let removed = client.handle().remove_master(master).await;
    // Shutdown joins the store task that deletes the entry and key.
    client.shutdown().await;
    removed.map_err(Error::runtime)?;
    let registry = FileRegistry::new(settings.registry_path());
    let left = blocking(move || registry.entries()).await?;
    if left.iter().any(|entry| entry.id() == master) {
        return Err(cli_err!(
            LocalStore,
            "the master is still registered; the registry could not be updated"
        ));
    }
    if json {
        output::json_line(&json!({ "removed": master.to_string(), "label": label }))?;
    } else {
        output::line(&format!("removed {label} ({master})"))?;
    }
    Ok(Exit::Success)
}
