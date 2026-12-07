//! `revoke-device`: the local master revokes a device, the last one included, and closes
//! its live connections (S3-1 §7.4).
use crate::prelude::*;

use std::{path::Path, time::Instant};

use id_base::DeviceId;
use master_runtime::{LocalRevocation, MasterRuntime};
use observe_base::tracing::{info, warn};

use super::{refused, round_trip};
use crate::DeviceConnections;

const REVOKED: &str = "ok revoked";
const ALREADY_REVOKED: &str = "ok already-revoked";
const UNKNOWN_DEVICE: &str = "err unknown-device";

/// What a running master answered to [`request_revoke`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AdminRevocation {
    /// The device is revoked now and its connections are closed.
    Revoked,
    /// It was revoked before; nothing changed.
    AlreadyRevoked,
    /// No device has this id.
    UnknownDevice,
}

/// Answers `revoke-device <device id>`; `arguments` is what follows the command.
pub(super) async fn answer(
    arguments: &str,
    runtime: &MasterRuntime,
    connections: &DeviceConnections,
) -> String {
    let Ok(device) = arguments.parse::<DeviceId>() else {
        return String::from("err invalid request");
    };
    match runtime.revoke_device_locally(device).await {
        Ok(LocalRevocation::Revoked(_)) => {
            let closed = connections.revoke(device);
            info!(device = %device, closed, "device revoked locally");
            String::from(REVOKED)
        }
        Ok(LocalRevocation::AlreadyRevoked(_)) => {
            // Idempotent: no connection of a revoked device stays open.
            connections.revoke(device);
            String::from(ALREADY_REVOKED)
        }
        Err(error) => match error.kind() {
            master_runtime::ErrorKind::Catalog {
                kind:
                    catalog::ErrorKind::NotFound {
                        entity: catalog::CatalogEntity::Device,
                    },
            } => String::from(UNKNOWN_DEVICE),
            _ => {
                warn!(error = %error, "admin revoke failed");
                String::from("err device not revoked")
            }
        },
    }
}

/// Revokes `device` on a running master over its admin socket (`hn-code-master devices
/// revoke`). The master may revoke its last device this way, and closes every live
/// connection of the device.
///
/// # Errors
///
/// [`ErrorKind::Io`] when the socket cannot be reached (no master is running),
/// [`ErrorKind::Timeout`] at `deadline`, [`ErrorKind::Admin`] when the master refused or
/// answered malformed, [`ErrorKind::Invalid`] on `admin_socket` for a path too long for
/// the platform.
///
/// # Cancellation
///
/// Dropping the future closes the socket; a revocation the master already started still
/// commits and closes the device's connections.
///
/// # Panics
///
/// Never panics.
pub async fn request_revoke(
    socket: &Path,
    device: DeviceId,
    deadline: Instant,
) -> Result<AdminRevocation, Error> {
    let line = round_trip(socket, format!("revoke-device {device}\n"), deadline).await?;
    match line.as_str() {
        REVOKED => Ok(AdminRevocation::Revoked),
        ALREADY_REVOKED => Ok(AdminRevocation::AlreadyRevoked),
        UNKNOWN_DEVICE => Ok(AdminRevocation::UnknownDevice),
        _ => Err(refused(&line)),
    }
}
