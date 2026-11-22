//! Performing effects and turning connection events into inputs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::VecDeque;

use client_state::view::{ClientEvent, Intent};
use client_state::{ConnectionId, Effect, Input, OutboundFrame, TransportEvent};
use codec_json::JsonCodec;
use codec_postcard::PostcardCodec;
use crypto::StaticPublicKey;
use id_base::MasterId;
use protocol::{
    Body, ClientBody, Codec, DecodeContext, Direction, MAX_BODY, UNPAIRED_MAX_BODY, WireCodec,
};
use tokio::sync::mpsc;

use super::{Live, Owner};
use crate::connection::{self, ConnEvent, ConnectionPlan, Outbound};
use crate::events::RuntimeEvent;

impl Owner {
    pub(super) fn perform(&mut self, effect: Effect, queue: &mut VecDeque<Input>) {
        match effect {
            Effect::Connect {
                master,
                conn,
                endpoints,
            } => self.connect(master, conn, endpoints, queue),
            Effect::Disconnect { master, conn } => {
                // Dropping the queue lets the writer flush what is queued, then close.
                if self.live.get(&master).is_some_and(|live| live.conn == conn) {
                    self.live.remove(&master);
                }
            }
            Effect::Send {
                master,
                conn,
                frame,
            } => self.send(master, conn, frame, queue),
            Effect::UseCodec {
                master,
                conn,
                codec,
                max_body,
            } => {
                if let Some(live) = self.live.get_mut(&master).filter(|live| live.conn == conn) {
                    live.codec = Some((codec, max_body));
                }
            }
            Effect::Wake(at) => self.wake = Some(at),
            Effect::Emit(event) => {
                if let ClientEvent::Paired { master, device, .. } = &event {
                    self.store_pairing(*master, *device);
                }
                self.emit(RuntimeEvent::Client(event));
            }
            Effect::Persist(write) => self.persist(write),
            // Effects this build does not perform yet (blob fetches).
            _ => {}
        }
    }

    fn connect(
        &mut self,
        master: MasterId,
        conn: ConnectionId,
        endpoints: Vec<String>,
        queue: &mut VecDeque<Input>,
    ) {
        self.live.remove(&master);
        let Some(slot) = self.slots.get(&master) else {
            return queue.push_back(failed(master, conn));
        };
        let channel = secure_channel::ClientConfig::new(
            slot.device.clone(),
            StaticPublicKey::from_bytes(slot.record.master_key),
            master.into_bytes(),
        );
        let plan = ConnectionPlan {
            master,
            conn,
            endpoints,
            channel,
            io_timeout: self.config.io_timeout,
            handshake_timeout: self.config.handshake_timeout,
        };
        let (frames, receiver) = mpsc::channel(self.config.connection_queue);
        let inputs = self.input_sender.clone();
        let failures = self.failure_sender.clone();
        let spawned = self.tasks.spawn("connection", move |token| {
            connection::run(plan, receiver, inputs, failures, token)
        });
        match spawned {
            Ok(()) => {
                self.live.insert(
                    master,
                    Live {
                        conn,
                        frames,
                        codec: None,
                    },
                );
            }
            Err(_) => queue.push_back(failed(master, conn)),
        }
    }

    fn send(
        &mut self,
        master: MasterId,
        conn: ConnectionId,
        frame: OutboundFrame,
        queue: &mut VecDeque<Input>,
    ) {
        let Some(live) = self.live.get(&master).filter(|live| live.conn == conn) else {
            return;
        };
        let corr = frame.parts.corr;
        let goodbye = matches!(frame.body, ClientBody::Goodbye(_));
        let Some(bytes) = encode(live.codec, frame) else {
            return queue.push_back(Input::EncodeFailed { master, conn, corr });
        };
        let outbound = if goodbye {
            Outbound::Goodbye(bytes)
        } else {
            Outbound::Frame(bytes)
        };
        match live.frames.try_send(outbound) {
            Ok(()) => {}
            // Over the outbound budget: close this connection (S3-1 §5.2).
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.live.remove(&master);
                queue.push_back(failed(master, conn));
            }
            // The task ended and reports that itself.
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    pub(super) fn on_connection(&mut self, master: MasterId, conn: ConnectionId, event: ConnEvent) {
        let current = self.live.get(&master).is_some_and(|live| live.conn == conn);
        match event {
            ConnEvent::Transport(event) => {
                if current && event != TransportEvent::Connected {
                    self.live.remove(&master);
                }
                self.apply(Input::Transport {
                    master,
                    conn,
                    event,
                });
            }
            ConnEvent::Handshake(peer) => self.apply(Input::Handshake { master, conn, peer }),
            ConnEvent::WrongKey => {
                self.emit(RuntimeEvent::WrongMasterKey { master });
                if current {
                    // Retrying cannot help: stop until the user acts.
                    let id = self.intents.next();
                    self.apply(Input::Intent(id, Intent::Disconnect(master)));
                }
            }
            ConnEvent::Plaintext(bytes) => {
                let Some(live) = self.live.get(&master).filter(|live| live.conn == conn) else {
                    return;
                };
                match decode(live.codec, &bytes) {
                    Some(frame) => self.apply(Input::Frame {
                        master,
                        conn,
                        frame: Box::new(frame),
                    }),
                    // An unreadable header ends the connection.
                    None => {
                        self.live.remove(&master);
                        self.apply(failed(master, conn));
                    }
                }
            }
        }
    }
}

fn failed(master: MasterId, conn: ConnectionId) -> Input {
    Input::Transport {
        master,
        conn,
        event: TransportEvent::Failed,
    }
}

/// Hello is always JSON; later frames use the negotiated codec and body limit.
fn encode(codec: Option<(WireCodec, usize)>, frame: OutboundFrame) -> Option<Vec<u8>> {
    let encoded = match (frame.body, codec) {
        (ClientBody::Hello(hello), _) => codec_json::encode_hello(&hello).ok(),
        (body, Some((codec, max_body))) => {
            let body = Body::Client(body);
            match codec {
                WireCodec::Postcard => PostcardCodec.encode(frame.parts, &body, max_body),
                WireCodec::Json => JsonCodec.encode(frame.parts, &body, max_body),
            }
            .ok()
        }
        // Nothing but Hello can precede the negotiated codec.
        (_, None) => None,
    };
    encoded.map(protocol::FrameBytes::into_vec)
}

/// Bootstrap frames before `UseCodec` are JSON. `None` for an unreadable header.
fn decode(codec: Option<(WireCodec, usize)>, bytes: &[u8]) -> Option<protocol::Decoded> {
    let context = DecodeContext {
        direction: Direction::ServerToClient,
        max_body: codec.map_or(UNPAIRED_MAX_BODY, |(_, max_body)| max_body),
    };
    match codec.map(|(codec, _)| codec) {
        Some(WireCodec::Postcard) => PostcardCodec.decode(bytes, context),
        Some(WireCodec::Json) | None => JsonCodec.decode(bytes, context),
    }
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_uses_unpaired_and_negotiated_body_limits() {
        let negotiated_frame = protocol::encode_frame(
            protocol::FrameHeaderParts::default(),
            protocol::Kind::PONG,
            &vec![0; 513],
            MAX_BODY,
        )
        .expect("test frame fits the protocol maximum");
        let unpaired = decode(None, negotiated_frame.as_slice()).expect("header is readable");
        assert!(!matches!(
            unpaired,
            protocol::Decoded::BodyError {
                reason: protocol::BodyFault::Frame(protocol::InvalidFrameReason::OVERSIZE),
                ..
            }
        ));
        let negotiated = decode(
            Some((WireCodec::Postcard, 512)),
            negotiated_frame.as_slice(),
        )
        .expect("header is readable");
        assert!(matches!(
            negotiated,
            protocol::Decoded::BodyError {
                reason: protocol::BodyFault::Frame(protocol::InvalidFrameReason::OVERSIZE),
                ..
            }
        ));

        let unpaired_frame = protocol::encode_frame(
            protocol::FrameHeaderParts::default(),
            protocol::Kind::PONG,
            &vec![0; UNPAIRED_MAX_BODY + 1],
            MAX_BODY,
        )
        .expect("test frame fits the protocol maximum");
        let unpaired = decode(None, unpaired_frame.as_slice()).expect("header is readable");
        assert!(matches!(
            unpaired,
            protocol::Decoded::BodyError {
                reason: protocol::BodyFault::Frame(protocol::InvalidFrameReason::OVERSIZE),
                ..
            }
        ));
    }
}
