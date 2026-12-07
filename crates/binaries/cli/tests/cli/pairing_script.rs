//! The fake master's devices and invites.
//!
//! The caller is "laptop"; `PHONE` is a second active device. The master
//! refuses to revoke its last active device. An invite labelled `CONSUMED`
//! answers like a keyed replay of an invite that was already used.

use client_state::re_exports::{DeviceId, InviteId};
use protocol::{
    ClientBody, Corr, DeviceInfo, DeviceKind, DeviceList, DeviceUpdated, InviteCreated,
    InviteInfoW, InviteList, InviteRevoked, InviteUri, IsSelf, PairingCode, PreconditionCurrent,
    Replayed, ServerBody, StaticPub, SubId, UnixMillis, WireActor,
};

use crate::fake::{Reply, Seen, Shared, hex};
use crate::queue_script::precondition;

/// The second device the master knows.
pub(crate) const PHONE: DeviceId = DeviceId::from_bytes([0x77; 32]);
/// The invite `ListInvites` reports.
pub(crate) const INVITE: InviteId = InviteId::from_bytes([0x61; 16]);
/// The invite `CreateInvite` creates.
pub(crate) const CREATED: InviteId = InviteId::from_bytes([0x62; 16]);
/// The code of `CREATED`; it must never reach a log.
pub(crate) const CODE: [u8; 16] = [0xd1; 16];
/// The label that makes `CreateInvite` answer `invite_consumed`.
pub(crate) const CONSUMED: &str = "consumed";

pub(crate) fn respond(
    shared: &Shared,
    peer: [u8; 32],
    corr: Corr,
    body: &ClientBody,
) -> Option<Vec<Reply>> {
    let seen = |what: Seen| shared.seen.lock().unwrap().push(what);
    let me = DeviceId::from_static_pub(&peer);
    let answer = match body {
        ClientBody::ListDevices(_) => ServerBody::DeviceList(DeviceList {
            devices: [me, PHONE]
                .into_iter()
                .map(|device| info(shared, device, me))
                .collect(),
        }),
        ClientBody::RenameDevice(rename) => {
            seen(Seen::RenameDevice(rename.name.clone()));
            let mut device = info(shared, rename.device_id, me);
            device.name.clone_from(&rename.name);
            ServerBody::DeviceUpdated(DeviceUpdated {
                device,
                replayed: Replayed::No,
            })
        }
        ClientBody::RevokeDevice(revoke) => {
            seen(Seen::RevokeDevice(revoke.device_id));
            let mut revoked = shared.revoked.lock().unwrap();
            let active = [me, PHONE]
                .into_iter()
                .filter(|device| !revoked.contains(device))
                .count();
            if active <= 1 && !revoked.contains(&revoke.device_id) {
                precondition(
                    &PreconditionCurrent::LastDevice,
                    "the last active device cannot be revoked remotely",
                )
            } else {
                revoked.insert(revoke.device_id);
                drop(revoked);
                ServerBody::DeviceUpdated(DeviceUpdated {
                    device: info(shared, revoke.device_id, me),
                    replayed: Replayed::No,
                })
            }
        }
        ClientBody::ListInvites(_) => ServerBody::InviteList(InviteList {
            invites: vec![InviteInfoW {
                invite_id: INVITE,
                label: String::from("tablet"),
                created_by: WireActor::Master,
                expires_at_ms: UnixMillis(9_000),
                used_at_ms: None,
                used_by: None,
                attempts_left: 5,
            }],
        }),
        ClientBody::CreateInvite(create) => {
            seen(Seen::CreateInvite {
                label: create.label.clone(),
                ttl_s: create.ttl_s,
            });
            if create.label == CONSUMED {
                precondition(
                    &PreconditionCurrent::InviteConsumed,
                    "the invite was already used",
                )
            } else {
                let key = *shared.key.public_key().as_bytes();
                ServerBody::InviteCreated(InviteCreated {
                    invite_id: CREATED,
                    code: PairingCode::from_bytes(CODE),
                    master_id: shared.master_id(),
                    master_static_pub: StaticPub::from_bytes(key),
                    endpoints: vec![String::from("ws://127.0.0.1:1")],
                    expires_at_ms: UnixMillis(9_000),
                    uri: InviteUri::new(format!(
                        "hn-code://pair?key={}&invite={CREATED}&code={}&endpoint=ws%3A%2F%2F127.0.0.1%3A1",
                        hex(&key),
                        hex(&CODE)
                    )),
                })
            }
        }
        ClientBody::RevokeInvite(revoke) => {
            seen(Seen::RevokeInvite(revoke.invite_id));
            ServerBody::InviteRevoked(InviteRevoked {
                invite_id: revoke.invite_id,
                replayed: Replayed::No,
            })
        }
        _ => return None,
    };
    Some(vec![(corr, SubId(0), answer)])
}

fn info(shared: &Shared, device: DeviceId, me: DeviceId) -> DeviceInfo {
    let revoked = shared.revoked.lock().unwrap().contains(&device);
    DeviceInfo {
        device_id: device,
        name: String::from(if device == me { "laptop" } else { "phone" }),
        kind: if device == me {
            DeviceKind::CLI
        } else {
            DeviceKind::MOBILE
        },
        paired_at_ms: UnixMillis(1_000),
        paired_via: None,
        last_seen_ms: UnixMillis(2_000),
        revoked_at_ms: revoked.then_some(UnixMillis(3_000)),
        revoked_by: revoked.then_some(WireActor::Device(me)),
        this_connection: if device == me {
            IsSelf::Yes
        } else {
            IsSelf::No
        },
        ext: Vec::new(),
    }
}
