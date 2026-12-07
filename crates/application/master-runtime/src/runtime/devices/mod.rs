//! Invite listing and revocation, device rename and revocation (S3-1 §7.3, §7.4).
use crate::prelude::*;

use catalog::{Actor, Device, DeviceName, Invite, PageLimit};
use id_base::{DeviceId, IdempotencyKey, InviteId};

use super::MasterRuntime;
use crate::{CommandOutcome, LocalRevocation, pairing};

impl MasterRuntime {
    /// Lists invites newest first, without codes.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_invites(&self, limit: PageLimit) -> Result<Vec<Invite>, Error> {
        self.shared
            .call(
                self.shared.store().list_invites(limit),
                "invites not listed",
            )
            .await
    }

    /// Revokes an open invite; a used, expired or already revoked one is returned
    /// unchanged. Its code is no longer replayed.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Invite}` or `IdempotencyConflict`, `Timeout`. Nothing is
    /// written on error.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn revoke_invite(
        &self,
        invite_id: InviteId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<Invite>, Error> {
        pairing::revoke_invite(&self.shared, invite_id, by, key).await
    }

    /// Renames a device.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Device}` or `IdempotencyConflict`, `Timeout`. Nothing is
    /// written on error.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn rename_device(
        &self,
        device_id: DeviceId,
        name: DeviceName,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<Device>, Error> {
        pairing::rename_device(&self.shared, device_id, name, by, key).await
    }

    /// Revokes a device for a remote caller; a device may revoke itself. Repeating keeps
    /// the first attribution. Live connections are the caller's to close.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Device}`, `PreconditionFailed{LastDevice}` when it is the
    /// last unrevoked device (only the local master may revoke that one), or
    /// `IdempotencyConflict`; `Timeout`. Nothing is written on error.
    ///
    /// # Cancellation
    ///
    /// The revocation is one transaction: dropping the future leaves it either committed
    /// or not written.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn revoke_device(
        &self,
        device_id: DeviceId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<Device>, Error> {
        pairing::revoke_device(&self.shared, device_id, by, key).await
    }

    /// Revokes a device for the local master CLI (`hn-code-master devices revoke`), attributed
    /// to the master; unlike [`Self::revoke_device`] it may revoke the last device. An
    /// already revoked device is returned unchanged as `AlreadyRevoked`. Live connections
    /// are the caller's to close.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Device}`, `Timeout`, `Internal` when the clock is
    /// unavailable. Nothing is written on error.
    ///
    /// # Cancellation
    ///
    /// The revocation is one transaction: dropping the future leaves it either committed
    /// or not written.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn revoke_device_locally(
        &self,
        device_id: DeviceId,
    ) -> Result<LocalRevocation, Error> {
        pairing::revoke_device_locally(&self.shared, device_id).await
    }
}
