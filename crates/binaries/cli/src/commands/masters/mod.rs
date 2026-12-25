//! `hn-code masters add|ls|set|rm`.
use crate::prelude::*;

use client_runtime::re_exports::view::{Intent, IntentReply, Mutation};
use client_runtime::re_exports::{MasterId, RegistryRecord};
use client_runtime::{ClientHandle, RuntimeEvent};
use client_state::view::{ClientEvent, DeviceView, InviteParts};
use observe_base::tracing::debug;
use serde_json::json;

use super::unexpected;
use crate::args::{MastersAdd, MastersRm, MastersSet, Switch};
use crate::client::{Client, blocking, select};
use crate::config::{Settings, default_device_name};
use crate::invite;
use crate::output;
use crate::secret::read_secret;
use crate::store::Store;

/// Pairs with the master an invite names; the invite is read from stdin. A
/// master that is already registered gets its endpoints, label and device
/// credential replaced ("updated"); a refused invite changes nothing.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a malformed invite, [`ErrorKind::Pairing`] when the master refuses the invite, and
/// [`ErrorKind::Unreachable`] when it cannot be reached or is not the pinned key.
pub(crate) async fn add(settings: &Settings, args: MastersAdd, json: bool) -> Result<Exit, Error> {
    let parts = read_invite(&args).await?;
    add_parts(settings, args, parts, json).await
}

pub(super) async fn add_parts(
    settings: &Settings,
    args: MastersAdd,
    parts: InviteParts,
    json: bool,
) -> Result<Exit, Error> {
    let paired = pair_parts(settings, args, parts).await?;
    if json {
        output::json_line(&json!({
            "master": paired.record.as_ref().map(output::master),
            "device": { "id": paired.device.id.to_string(), "name": paired.device.name },
            "updated": paired.known,
        }))?;
    } else {
        let verb = if paired.known {
            "updated"
        } else {
            "paired with"
        };
        output::line(&format!(
            "{verb} {} as {}",
            paired.label, paired.device.name
        ))?;
    }
    Ok(Exit::Success)
}

/// What a finished pairing stored.
pub(super) struct Paired {
    pub(super) record: Option<RegistryRecord>,
    pub(super) device: DeviceView,
    pub(super) label: String,
    /// The master was already registered; its entry was updated.
    pub(super) known: bool,
}

/// Pairs with the master `parts` names and prints nothing.
pub(super) async fn pair_parts(
    settings: &Settings,
    args: MastersAdd,
    parts: InviteParts,
) -> Result<Paired, Error> {
    let device_name = args.device_name.clone().unwrap_or_else(default_device_name);
    let mut client = Client::start(settings).await?;
    let existing = client
        .records()
        .iter()
        .find(|record| record.master_id() == parts.master())
        .map(|record| record.label.clone());
    let known = existing.is_some();
    // Re-pairing keeps the stored name unless `--label` gives a new one.
    let label = args
        .label
        .clone()
        .or(existing)
        .or_else(|| parts.label().map(str::to_owned));
    let invite = invite::into_invite(&parts, label, device_name);
    let label = invite.label.clone();
    let result = tokio::select! {
        result = pair(&mut client, invite) => result,
        () = super::interrupted() => Err(cli_err!(Interrupted, "pairing interrupted")),
    };
    let record = result.as_ref().ok().and_then(|(master, _)| {
        client
            .handle()
            .snapshot()
            .master(*master)
            .and_then(|view| view.record().cloned())
    });
    client.shutdown().await;
    let (_, device) = result?;
    Ok(Paired {
        record,
        device,
        label,
        known,
    })
}

async fn read_invite(args: &MastersAdd) -> Result<InviteParts, Error> {
    match (&args.master_key, args.invite_id) {
        (Some(key), Some(invite_id)) => {
            let code = blocking(|| read_secret("Pairing code: ")).await?;
            invite::from_parts(key, invite_id, &args.endpoint, code.as_str()?)
        }
        _ => {
            let uri = blocking(|| read_secret("Invite URI: ")).await?;
            invite::from_uri(uri.as_str()?)
        }
    }
}

async fn pair(
    client: &mut Client,
    invite: client_runtime::Invite,
) -> Result<(MasterId, DeviceView), Error> {
    debug!(?invite, "pairing");
    let handle: ClientHandle = client.handle().clone();
    let master = handle.add_master(invite).await.map_err(Error::runtime)?;
    let deadline = client.deadline();
    let mut device = None;
    loop {
        let event = tokio::time::timeout_at(deadline, client.next_event())
            .await
            .map_err(|_elapsed| cli_err!(Unreachable, "pairing did not finish in time"))?
            .ok_or_else(|| cli_err!(Runtime, "the client runtime stopped"))?;
        if let Some(done) = pairing_step(master, event, &mut device)? {
            return Ok((master, done));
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
                client_present::master_phase(phase, Some(master))
                    .headline(client_present::Case::Lower)
            ));
        }
        RuntimeEvent::WrongMasterKey { master: wrong } if wrong == master => {
            return Err(cli_err!(
                Unreachable,
                "the master identity does not match the invitation"
            ));
        }
        RuntimeEvent::LocalStoreFailed {
            master: Some(failed),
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

/// Reads the registry without starting the runtime.
pub(super) async fn registry(settings: &Settings) -> Result<Vec<RegistryRecord>, Error> {
    let settings = settings.clone();
    blocking(move || {
        let store = Store::open(&settings)?;
        let records = store.masters();
        store.close();
        records
    })
    .await
}

/// Lists the registry without connecting.
///
/// # Errors
///
/// [`ErrorKind::LocalStore`] when `client.db` cannot be opened or read.
pub(crate) async fn list(settings: &Settings, json: bool) -> Result<Exit, Error> {
    let records = registry(settings).await?;
    if json {
        let masters: Vec<_> = records.iter().map(output::master).collect();
        output::json_line(&json!({ "masters": masters }))?;
    } else {
        let rows: Vec<_> = records.iter().map(output::master_text).collect();
        output::lines_or_note(&rows, "No masters yet. Set one up with `hn-code setup`.")?;
    }
    Ok(Exit::Success)
}

/// Changes a master's local settings without connecting.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when no or several masters match,
/// [`ErrorKind::LocalStore`] when `client.db` cannot be used.
pub(crate) async fn set(settings: &Settings, args: MastersSet, json: bool) -> Result<Exit, Error> {
    let settings = settings.clone();
    let record = blocking(move || {
        let store = Store::open(&settings)?;
        let changed = store.masters().and_then(|records| {
            let master = select(&records, Some(&args.master))?;
            store.set_auto_connect(master, args.auto_connect == Switch::On)
        });
        store.close();
        changed
    })
    .await?;
    if json {
        output::json_line(&json!({ "master": output::master(&record) }))?;
    } else {
        output::line(&output::master_text(&record))?;
    }
    Ok(Exit::Success)
}

/// Forgets a master: disconnects it and removes its registry entry, cached
/// data, stored outbox and this device's key for it. With `--revoke` this
/// device is revoked on the master first.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when no or several masters match, before starting the
/// runtime; with `--revoke`, the revocation's failure (nothing is forgotten
/// then, and the master's last active device exits with
/// [`ErrorKind::Conflict`]); [`ErrorKind::LocalStore`] when the entry is still
/// registered after the runtime stopped.
pub(crate) async fn remove(
    settings: &Settings,
    args: MastersRm,
    json: bool,
) -> Result<Exit, Error> {
    let records = registry(settings).await?;
    let master = select(&records, Some(&args.master))?;
    let label = records
        .iter()
        .find(|record| record.master_id() == master)
        .map(|record| record.label.clone())
        .unwrap_or_default();
    let focused = settings.clone().with_master(Some(args.master.clone()));
    let mut client = Client::start(&focused).await?;
    if args.revoke
        && let Err(error) = revoke_self(&mut client, master).await
    {
        client.shutdown().await;
        return Err(error);
    }
    let removed = client.handle().remove_master(master).await;
    // Shutdown joins the store task that deletes the entry and key.
    client.shutdown().await;
    removed.map_err(Error::runtime)?;
    let left = registry(settings).await?;
    if left.iter().any(|record| record.master_id() == master) {
        return Err(cli_err!(
            LocalStore,
            "the master is still registered; the registry could not be updated"
        ));
    }
    if json {
        output::json_line(&json!({
            "removed": master.to_string(),
            "label": label,
            "revoked": args.revoke,
        }))?;
    } else {
        output::line(&format!("removed {label}"))?;
    }
    Ok(Exit::Success)
}

/// Revokes this device on `master`.
async fn revoke_self(client: &mut Client, master: MasterId) -> Result<(), Error> {
    client.ready(master).await?;
    let device = client
        .own_device(master)
        .ok_or_else(|| cli_err!(Runtime, "this device's id on the master is unknown"))?;
    match client
        .request(Intent::Mutate(Mutation::RevokeDevice { master, device }))
        .await?
    {
        IntentReply::Device(..) => Ok(()),
        IntentReply::Done
        | IntentReply::Project(..)
        | IntentReply::Session(..)
        | IntentReply::Profile(..)
        | IntentReply::Enqueued(..)
        | IntentReply::StopAccepted(..)
        | IntentReply::Projects(..)
        | IntentReply::Sessions { .. }
        | IntentReply::SessionDetail(..)
        | IntentReply::Profiles { .. }
        | IntentReply::SessionDefaults(..)
        | IntentReply::ModelServer(..)
        | IntentReply::ProjectEnvironment(..)
        | IntentReply::EnvironmentSource(..)
        | IntentReply::MasterInfo(..)
        | IntentReply::Models(..)
        | IntentReply::LocalModels(..)
        | IntentReply::ProbedLocalModels(..)
        | IntentReply::BlobChunk(..)
        | IntentReply::ScratchPage(..)
        | IntentReply::ScratchChunk(..)
        | IntentReply::Children(..)
        | IntentReply::Scripts(..)
        | IntentReply::ToolArgs(..)
        | IntentReply::ApprovalResponded(..)
        | IntentReply::PlanResponded(..)
        | IntentReply::ChoiceResponded(..)
        | IntentReply::SummaryChoice(_)
        | IntentReply::QueueItemEdited(..)
        | IntentReply::SessionDeleted(..)
        | IntentReply::Queue { .. }
        | IntentReply::Approvals { .. }
        | IntentReply::Devices(..)
        | IntentReply::Invites(..)
        | IntentReply::InviteCreated(..)
        | IntentReply::InviteRevoked(..)
        | IntentReply::WorkItem(..) => Err(unexpected()),
    }
}
