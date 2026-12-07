//! Local master settings in `client.db`, written the way `hn-code masters set` does.
use crate::prelude::*;

use client_runtime::re_exports::{ClientRegistry, MasterId, RegistryRecord};

/// Turns `master`'s connect-on-start on or off; the rest of its entry stays.
/// Takes effect at the next start. Blocks on the store.
///
/// # Errors
///
/// [`ErrorKind::LocalStore`] for an unknown master or when the registry cannot
/// be read or written; nothing changes then.
pub(crate) fn set_auto_connect(
    registry: &dyn ClientRegistry,
    master: MasterId,
    auto_connect: bool,
) -> Result<RegistryRecord, Error> {
    let mut record = registry
        .masters()
        .map_err(|error| gui_err!(LocalStore, "master registry cannot be read", error))?
        .into_iter()
        .find(|record| record.master_id() == master)
        .ok_or_else(|| gui_err!(LocalStore, "the master is not registered"))?;
    record.auto_connect = auto_connect;
    registry
        .upsert_master(&record)
        .map_err(|error| gui_err!(LocalStore, "master registry cannot be written", error))?;
    Ok(record)
}
