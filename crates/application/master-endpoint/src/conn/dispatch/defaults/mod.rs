//! Saved session defaults (0x021E..0x0220).
use crate::prelude::*;

use catalog::{Permission, SessionDefaults, SessionMode};
use protocol::{
    Kind, Mode, ServerBody, SessionDefaultsInfo, SessionDefaultsW, SetSessionDefaults, WireError,
};

use super::failed;
use crate::{conn::Conn, wire::errors::malformed_request};

pub(super) async fn get(conn: &Conn) -> Result<ServerBody, WireError> {
    let defaults = conn
        .shared
        .runtime
        .session_defaults()
        .await
        .map_err(failed(conn, Kind::GET_SESSION_DEFAULTS))?;
    Ok(reply(defaults))
}

pub(super) async fn set(conn: &Conn, body: &SetSessionDefaults) -> Result<ServerBody, WireError> {
    let defaults = defaults(&body.defaults)?;
    conn.shared
        .runtime
        .set_session_defaults(defaults)
        .await
        .map_err(failed(conn, Kind::SET_SESSION_DEFAULTS))?;
    Ok(reply(defaults))
}

fn reply(defaults: SessionDefaults) -> ServerBody {
    ServerBody::SessionDefaultsInfo(SessionDefaultsInfo {
        defaults: SessionDefaultsW {
            mode: match defaults.mode {
                SessionMode::Ask => Mode::ASK,
                SessionMode::Plan => Mode::PLAN,
                SessionMode::Agent => Mode::AGENT,
            },
            default_profile: defaults.default_profile,
            edit: permission_out(defaults.edit),
            run_commands: permission_out(defaults.run_commands),
        },
    })
}

fn defaults(wire: &SessionDefaultsW) -> Result<SessionDefaults, WireError> {
    let mode = match wire.mode {
        Mode::ASK => SessionMode::Ask,
        Mode::PLAN => SessionMode::Plan,
        Mode::AGENT => SessionMode::Agent,
        _ => return Err(malformed_request("mode")),
    };
    Ok(SessionDefaults {
        mode,
        default_profile: wire.default_profile,
        edit: permission_in(wire.edit, "edit")?,
        run_commands: permission_in(wire.run_commands, "run_commands")?,
    })
}

fn permission_in(
    permission: protocol::Permission,
    field: &'static str,
) -> Result<Permission, WireError> {
    match permission {
        protocol::Permission::ASK => Ok(Permission::Ask),
        protocol::Permission::ALLOW => Ok(Permission::Allow),
        _ => Err(malformed_request(field)),
    }
}

const fn permission_out(permission: Permission) -> protocol::Permission {
    match permission {
        Permission::Ask => protocol::Permission::ASK,
        Permission::Allow => protocol::Permission::ALLOW,
    }
}
