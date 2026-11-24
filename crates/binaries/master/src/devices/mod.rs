//! `tau-master devices list|revoke`: the paired devices, read straight from `master.db`.
//! Revoking holds the data-directory lock, so it runs only while no master does; it may
//! revoke the last device, which no paired client can (S3-1 §7.4).
use crate::prelude::*;

use std::{path::Path, time::Duration};

use catalog::{
    Actor, CatalogEntity, Device, DeviceKind, MasterStore, PageLimit, RevokeDevice, RevokeOrigin,
    re_exports::Timestamp,
};
use id_base::DeviceId;
use master_sqlite::{SqliteMasterStore, re_exports::OpenMode};

use crate::{
    compose::{self, Pool},
    config::Settings,
};

/// One store call.
const STORE_DEADLINE: Duration = Duration::from_secs(30);

/// What `devices revoke` did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Revoked {
    /// The device is revoked now.
    Now,
    /// It was revoked before; nothing changed.
    Already,
}

/// Lists every device, oldest pairing first, as `id state kind name` lines. Reads
/// read-only when a running master holds the data directory.
///
/// # Errors
///
/// `DataDir` or `Store` when the directory or `master.db` cannot be opened or read,
/// `Timeout` past a deadline.
pub(crate) async fn list(settings: &Settings) -> Result<String, Error> {
    let pool = Pool::new();
    let result = async {
        let (dir, mode) = match compose::open_data_dir(&pool, settings.data_dir()).await {
            Ok(dir) => (Some(dir), OpenMode::Existing),
            Err(error) if matches!(error.kind(), ErrorKind::DataDirLocked) => {
                (None, OpenMode::ReadOnly)
            }
            Err(error) => return Err(error),
        };
        let store = open_store(settings.data_dir(), mode).await?;
        let limit = PageLimit::try_from(PageLimit::MAX)
            .map_err(|error| master_err!(Store, "device page limit is invalid", error))?;
        let listed = deadline(MasterStore::list_devices(&store, limit)).await;
        store.close().await;
        drop(dir);
        let devices = listed?.map_err(|error| master_err!(Store, "devices not listed", error))?;
        Ok(render(&devices))
    }
    .await;
    pool.close().await;
    result
}

/// Revokes `device` as the local master, which may revoke the last one.
///
/// # Errors
///
/// `Usage` for a malformed id, `UnknownDevice` when no such device is paired,
/// `DataDirLocked` while a master runs, `DataDir`, `Store` or `Timeout`. Nothing is
/// written on error.
pub(crate) async fn revoke(settings: &Settings, device: &str) -> Result<Revoked, Error> {
    let device_id: DeviceId = device
        .parse()
        .map_err(|error| master_err!(Usage, "device id is malformed", error))?;
    let pool = Pool::new();
    let result = async {
        let dir = compose::open_data_dir(&pool, settings.data_dir())
            .await
            .map_err(|error| match error.kind() {
                ErrorKind::DataDirLocked => master_err!(
                    DataDirLocked,
                    "a master is running: stop it to revoke locally, or revoke from a paired client",
                    error
                ),
                _ => error,
            })?;
        let store = open_store(settings.data_dir(), OpenMode::Existing).await?;
        let revoked = revoke_in(&store, device_id).await;
        store.close().await;
        drop(dir);
        revoked
    }
    .await;
    pool.close().await;
    result
}

async fn revoke_in(store: &SqliteMasterStore, device_id: DeviceId) -> Result<Revoked, Error> {
    let current = deadline(MasterStore::get_device(store, device_id))
        .await?
        .map_err(|error| match error.kind() {
            catalog::ErrorKind::NotFound {
                entity: CatalogEntity::Device,
            } => master_err!(UnknownDevice, "no device has this id", error),
            _ => master_err!(Store, "device not read", error),
        })?;
    if current.is_revoked() {
        return Ok(Revoked::Already);
    }
    let at = Timestamp::now().map_err(|error| master_err!(Runtime, "clock unavailable", error))?;
    let command = RevokeDevice {
        device_id,
        by: Actor::Master,
        at,
        origin: RevokeOrigin::LocalCli,
    };
    deadline(MasterStore::revoke_device(store, command, None))
        .await?
        .map_err(|error| master_err!(Store, "device not revoked", error))?;
    Ok(Revoked::Now)
}

async fn open_store(data_dir: &Path, mode: OpenMode) -> Result<SqliteMasterStore, Error> {
    let path = data_dir.join("master.db");
    if !path.is_file() {
        return Err(master_err!(
            DataDir,
            "no master database; start the master once first"
        ));
    }
    deadline(SqliteMasterStore::open(&path, mode))
        .await?
        .map_err(|error| master_err!(Store, "master database not opened", error))
}

async fn deadline<T>(work: impl Future<Output = T>) -> Result<T, Error> {
    tokio::time::timeout(STORE_DEADLINE, work)
        .await
        .map_err(|_elapsed| master_err!(Timeout, "master database did not answer in time"))
}

fn render(devices: &[Device]) -> String {
    let mut text = String::new();
    for device in devices {
        let parts = device.parts();
        let state = if device.is_revoked() {
            "revoked"
        } else {
            "active"
        };
        let kind = match parts.kind {
            DeviceKind::Cli => "cli",
            DeviceKind::Gui => "gui",
            DeviceKind::Mobile => "mobile",
            DeviceKind::Other => "other",
        };
        text.push_str(&format!(
            "{}\t{state}\t{kind}\t{}\n",
            parts.device_id,
            parts.name.as_str()
        ));
    }
    text
}
