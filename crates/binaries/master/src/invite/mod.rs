//! `hn-code-master invite`: a single-use pairing link from the running master over
//! `admin.sock`, or, when none holds the data directory, from the runtime started offline.
use crate::prelude::*;

use std::time::{Duration, Instant};

use catalog::{Actor, InviteLabel, InviteTtl};
use master_endpoint::{admin_socket_path, invite_link, request_invite};
use master_runtime::{CommandOutcome, CreateInvite, InviteCreated};

use crate::{
    compose::{self, Pool, Reaper},
    config::Settings,
};

/// One admin-socket exchange.
const ADMIN_DEADLINE: Duration = Duration::from_secs(15);
/// Creating the invite in the offline runtime.
const CREATE_DEADLINE: Duration = Duration::from_secs(30);

/// Creates an invite and returns its `hn-code://pair?…` link.
///
/// # Errors
///
/// `Usage` for a label or ttl out of range; `Invite` when the running master refused or
/// cannot be reached; startup errors of the offline runtime (`DataDir`, `Store`,
/// `Runtime`, `Timeout`). Nothing is created on error, except an invite whose link a
/// dropped admin answer never delivered; it expires unused.
pub(crate) async fn invite(
    settings: &Settings,
    label: &str,
    ttl: Duration,
) -> Result<String, Error> {
    let command = CreateInvite {
        label: InviteLabel::try_from(label)
            .map_err(|error| master_err!(Usage, "invite label is invalid", error))?,
        ttl: InviteTtl::try_from(ttl)
            .map_err(|error| master_err!(Usage, "invite ttl is out of range", error))?,
    };
    let pool = Pool::new();
    let result = match compose::open_data_dir(&pool, settings.data_dir()).await {
        Ok(dir) => offline(&pool, dir, settings, command).await,
        Err(error) if matches!(error.kind(), ErrorKind::DataDirLocked) => {
            online(settings, label, ttl).await
        }
        Err(error) => Err(error),
    };
    pool.close().await;
    result
}

/// Asks the master that holds the data directory.
async fn online(settings: &Settings, label: &str, ttl: Duration) -> Result<String, Error> {
    let socket = admin_socket_path(settings.data_dir());
    let link = request_invite(&socket, label, ttl, Instant::now() + ADMIN_DEADLINE)
        .await
        .map_err(|error| match error.kind() {
            master_endpoint::ErrorKind::Invalid {
                field: "admin_socket",
            } => master_err!(
                Invite,
                "the data directory path is too long for the admin socket; use a shorter one",
                error
            ),
            master_endpoint::ErrorKind::Io => master_err!(
                Invite,
                "a master holds the data directory but its admin socket is not reachable",
                error
            ),
            _ => master_err!(Invite, "the running master did not create an invite", error),
        })?;
    Ok(link.as_uri().to_owned())
}

/// Starts the runtime on the locked data directory, creates the invite and stops.
async fn offline(
    pool: &Pool,
    dir: master_runtime::DataDir,
    settings: &Settings,
    command: CreateInvite,
) -> Result<String, Error> {
    let endpoints = settings.advertised(settings.listen())?;
    let reaper = Reaper::start()?;
    let created = create_offline(pool, dir, settings, &reaper, command).await;
    let stopped = reaper.stop().await;
    let created = created?;
    stopped?;
    invite_link(&created.value, &endpoints)
        .map(|link| link.as_uri().to_owned())
        .ok_or_else(|| master_err!(Invite, "invite has no code"))
}

async fn create_offline(
    pool: &Pool,
    dir: master_runtime::DataDir,
    settings: &Settings,
    reaper: &Reaper,
    command: CreateInvite,
) -> Result<CommandOutcome<InviteCreated>, Error> {
    let runtime = compose::start(pool, dir, settings, reaper.handle()).await?;
    let created = tokio::time::timeout(
        CREATE_DEADLINE,
        runtime.create_invite(command, Actor::Master, None),
    )
    .await;
    let stopped = compose::stop(runtime, settings).await;
    let created = created
        .map_err(|_elapsed| master_err!(Timeout, "invite was not created in time"))?
        .map_err(|error| Error::runtime(error, "invite not created"))?;
    stopped?;
    Ok(created)
}
