//! `Hello` → `Welcome` or `Reject` (S3-2 §2), and unpaired admission (§8.1).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{net::IpAddr, time::Instant};

use catalog::{Device, DeviceStaticPub};
use observe_base::tracing::{debug, warn};
use protocol::{
    BootstrapExt, Capability, CodecName, Hello, LimitsW, PROTOCOL_VERSION, ProtocolRange, Reject,
    RejectReason, Welcome, WelcomeDevice, WelcomeMaster, WireCodec,
};
use runtime_base::CancellationToken;
use secure_channel::{RecvHalf, SendHalf};
use tokio::sync::OwnedSemaphorePermit;
use transport_base::RawMessage;

use crate::{
    admission::{DeviceSlot, SlotRefused},
    conn::Shared,
    transport::{RawReader, RawWriter, RecvOutcome},
    wire::outbound::millis,
};

/// How long a `Reject` may take to flush before the close.
const REJECT_FLUSH: std::time::Duration = std::time::Duration::from_secs(1);
/// Retry hint of a `busy` or `shutdown` reject.
const RETRY_MS: u32 = 1_000;

/// The admitted peer: paired with a device slot, or unpaired with an unpaired slot.
pub(crate) enum Admitted {
    Paired {
        device: Box<Device>,
        slot: DeviceSlot,
    },
    Unpaired {
        permit: OwnedSemaphorePermit,
    },
}

/// The outcome of a successful bootstrap.
pub(crate) struct Negotiated {
    pub(crate) codec: WireCodec,
    pub(crate) idle_ms: u32,
    pub(crate) admitted: Admitted,
}

/// The capabilities a paired connection is granted.
pub(crate) fn paired_capabilities() -> Vec<Capability> {
    [
        Capability::CONTROL,
        Capability::WORK,
        Capability::BLOBS,
        Capability::DELTAS,
        Capability::TOOL_ARGS_DELTAS,
    ]
    .into_iter()
    .map(Capability::new)
    .collect()
}

/// The limits a paired connection is granted.
fn configured_limits(shared: &Shared, mut limits: LimitsW) -> LimitsW {
    let parts = shared.config.parts();
    limits.max_inflight = u16::try_from(parts.max_inflight).unwrap_or(u16::MAX);
    limits.max_subscriptions = u16::try_from(parts.max_subscriptions).unwrap_or(u16::MAX);
    limits.max_queue_items = u16::try_from(shared.capacities.max_queue_items).unwrap_or(u16::MAX);
    limits
}

pub(crate) fn paired_limits(shared: &Shared, codec: WireCodec, idle_ms: u32) -> LimitsW {
    configured_limits(shared, LimitsW::paired(codec, idle_ms))
}

fn unpaired_limits(shared: &Shared, codec: WireCodec, idle_ms: u32) -> LimitsW {
    configured_limits(shared, LimitsW::unpaired(codec, idle_ms))
}

/// Reads `Hello` and answers it. `None` means the connection was refused and closed.
/// `revoke` closes the connection when its device is revoked later.
#[expect(
    clippy::too_many_arguments,
    reason = "the halves of one connection and its identity"
)]
pub(crate) async fn negotiate(
    shared: &Shared,
    reader: &mut dyn RawReader,
    writer: &mut dyn RawWriter,
    send: &mut SendHalf,
    recv: &mut RecvHalf,
    peer_key: [u8; 32],
    peer_addr: Option<IpAddr>,
    token: &CancellationToken,
    revoke: &CancellationToken,
) -> Option<Negotiated> {
    let deadline = Instant::now() + shared.config.parts().hello_deadline;
    let message = match reader.recv_until(deadline).await {
        RecvOutcome::Message(message) => message,
        RecvOutcome::Closed => return None,
        RecvOutcome::TimedOut => {
            reject(
                writer,
                send,
                &refusal(RejectReason::HelloTimeout, "no hello in time"),
            )
            .await;
            return None;
        }
    };
    let Ok(plaintext) = recv.decrypt(message.as_bytes()) else {
        close(writer).await;
        return None;
    };
    let hello = match codec_json::decode_hello(&plaintext) {
        Ok(hello) => hello,
        Err(error) => {
            debug!(error = %error, "invalid hello");
            reject(writer, send, &codec_json::invalid_hello_reject(&error)).await;
            return None;
        }
    };
    let negotiated = match admit(shared, &hello, peer_key, peer_addr, token, revoke).await {
        Ok(negotiated) => negotiated,
        Err(refused) => {
            reject(writer, send, &refused).await;
            return None;
        }
    };
    let welcome = welcome(shared, &negotiated);
    let sent = match codec_json::encode_welcome(&welcome) {
        Ok(frame) => {
            transmit(
                writer,
                send,
                frame.into_vec(),
                Instant::now() + shared.config.parts().write_deadline,
            )
            .await
        }
        Err(error) => {
            warn!(error = %error, "welcome not encoded");
            false
        }
    };
    if !sent {
        close(writer).await;
        return None;
    }
    Some(negotiated)
}

async fn admit(
    shared: &Shared,
    hello: &Hello,
    peer_key: [u8; 32],
    peer_addr: Option<IpAddr>,
    token: &CancellationToken,
    revoke: &CancellationToken,
) -> Result<Negotiated, Reject> {
    if hello.protocol.min > PROTOCOL_VERSION || hello.protocol.max < PROTOCOL_VERSION {
        let mut refused = refusal(
            RejectReason::UnsupportedVersion,
            "unsupported protocol version",
        );
        refused.supported = Some(ProtocolRange::V10);
        return Err(refused);
    }
    let Some(codec) = hello.codecs.iter().find_map(CodecName::codec) else {
        let mut refused = refusal(RejectReason::UnsupportedCodec, "no common codec");
        refused.codecs = Some(vec![WireCodec::Postcard.into(), WireCodec::Json.into()]);
        return Err(refused);
    };
    if hello.master_id != shared.master_id {
        let mut refused = refusal(RejectReason::WrongMaster, "this is another master");
        refused.master_id = Some(shared.master_id);
        return Err(refused);
    }
    if token.is_cancelled() {
        return Err(busy(RejectReason::Shutdown, "master is shutting down"));
    }
    let floor = shared.config.parts().min_idle_ms;
    let idle_ms = hello.idle_ms.clamp(floor, protocol::MAX_IDLE_MS);
    let authorized = shared
        .runtime
        .authorize_device(DeviceStaticPub::from_bytes(peer_key))
        .await;
    let admitted = match authorized {
        Ok(device) => {
            let slot = match shared
                .admission
                .device(device.parts().device_id, revoke.clone())
            {
                Ok(slot) => slot,
                Err(SlotRefused::Full) => {
                    return Err(busy(
                        RejectReason::Busy,
                        "too many connections of this device",
                    ));
                }
                // Revoked after the device read: the same answer as a revoked record.
                Err(SlotRefused::Revoked) => return Err(revoked()),
            };
            Admitted::Paired {
                device: Box::new(device),
                slot,
            }
        }
        Err(error) => match error.kind() {
            master_runtime::ErrorKind::Catalog {
                kind: catalog::ErrorKind::DeviceRevoked,
            } => return Err(revoked()),
            master_runtime::ErrorKind::Catalog {
                kind: catalog::ErrorKind::NotFound { .. },
            } => {
                if shared
                    .admission
                    .address_throttled(peer_addr, Instant::now())
                    .is_some()
                {
                    return Err(busy(RejectReason::Busy, "too many pairing attempts"));
                }
                let Some(permit) = shared.admission.unpaired() else {
                    return Err(busy(RejectReason::Busy, "too many unpaired connections"));
                };
                Admitted::Unpaired { permit }
            }
            _ => {
                warn!(error = %error, "device lookup failed");
                return Err(busy(RejectReason::Busy, "master is busy"));
            }
        },
    };
    Ok(Negotiated {
        codec,
        idle_ms,
        admitted,
    })
}

fn welcome(shared: &Shared, negotiated: &Negotiated) -> Welcome {
    let codec = negotiated.codec;
    let (device, capabilities, limits) = match &negotiated.admitted {
        Admitted::Paired { device, .. } => (
            Some(WelcomeDevice {
                id: device.parts().device_id,
                name: device.parts().name.as_str().to_owned(),
            }),
            paired_capabilities(),
            paired_limits(shared, codec, negotiated.idle_ms),
        ),
        Admitted::Unpaired { .. } => (
            None,
            vec![Capability::new(Capability::PAIR)],
            unpaired_limits(shared, codec, negotiated.idle_ms),
        ),
    };
    Welcome {
        protocol: PROTOCOL_VERSION,
        codec: codec.into(),
        master: WelcomeMaster {
            id: shared.master_id,
            name: shared.config.parts().master_name.clone(),
        },
        device,
        capabilities,
        limits,
        server_time_ms: time_base::Timestamp::now().map(millis).unwrap_or_default(),
        ext: BootstrapExt::default(),
    }
}

fn refusal(reason: RejectReason, message: &str) -> Reject {
    Reject {
        code: reason.into(),
        message: message.to_owned(),
        retry_after_ms: None,
        supported: None,
        codecs: None,
        master_id: None,
    }
}

/// `Reject{unauthorized}` for a revoked device key (S3-2 §2.4, `reason: revoked`).
fn revoked() -> Reject {
    refusal(RejectReason::Unauthorized, "revoked")
}

fn busy(reason: RejectReason, message: &str) -> Reject {
    let mut refused = refusal(reason, message);
    refused.retry_after_ms = Some(RETRY_MS);
    refused
}

async fn reject(writer: &mut dyn RawWriter, send: &mut SendHalf, refused: &Reject) {
    if let Ok(frame) = codec_json::encode_reject(refused) {
        transmit(
            writer,
            send,
            frame.into_vec(),
            Instant::now() + REJECT_FLUSH,
        )
        .await;
    }
    close(writer).await;
}

/// Encrypts and sends one frame; `false` when it was not sent.
pub(crate) async fn transmit(
    writer: &mut dyn RawWriter,
    send: &mut SendHalf,
    frame: Vec<u8>,
    deadline: Instant,
) -> bool {
    let Ok(ciphertext) = send.encrypt(&frame) else {
        return false;
    };
    writer
        .send_until(RawMessage::from_vec(ciphertext), deadline)
        .await
        .is_ok()
}

/// Closes the transport; a peer that already left is not a failure.
pub(crate) async fn close(writer: &mut dyn RawWriter) {
    if let Err(error) = writer.close_until(Instant::now() + REJECT_FLUSH).await {
        debug!(error = %error, "connection close failed");
    }
}
