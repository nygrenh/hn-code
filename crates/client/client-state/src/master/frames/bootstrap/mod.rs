//! `Welcome`, `Reject`, `Goodbye` and pairing.
use crate::prelude::*;

use protocol::{
    ClientBody, Goodbye, GoodbyeReason, Kind, PROTOCOL_VERSION, Pair, Paired, Reject, RejectReason,
    SubId, Welcome, WireCodec, WireError,
};

use super::{kind_name, millis};
use crate::correlation::Purpose;
use crate::master::{Ctx, MasterState, Negotiated};
use crate::view::{ClientEvent, DeviceView, MasterPhase, ProtocolViolation, RpcCode};
use crate::wire::inbound::rpc_failure;

impl MasterState {
    pub(super) fn on_welcome(&mut self, ctx: &mut Ctx<'_>, welcome: Welcome) {
        if self.phase != MasterPhase::Negotiating {
            self.violation(
                ctx,
                ProtocolViolation::UnexpectedFrame {
                    kind: kind_name(Kind::WELCOME),
                },
            );
            return self.fail_connection(ctx, None);
        }
        if welcome.master.id != self.id {
            return self.enter_terminal(ctx, MasterPhase::WrongMaster);
        }
        if welcome.protocol != PROTOCOL_VERSION {
            return self.enter_terminal(
                ctx,
                MasterPhase::VersionMismatch {
                    min: Some(welcome.protocol),
                    max: Some(welcome.protocol),
                },
            );
        }
        let codec = welcome
            .codec
            .codec()
            .filter(|codec: &WireCodec| ctx.config.codecs.contains(codec));
        let Some(codec) = codec else {
            self.violation(
                ctx,
                ProtocolViolation::UnexpectedFrame {
                    kind: kind_name(Kind::WELCOME),
                },
            );
            return self.fail_connection(ctx, None);
        };
        let limits = welcome.limits;
        self.negotiated = Some(Negotiated {
            codec,
            limits,
            capabilities: welcome.capabilities,
        });
        self.master_name = Some(welcome.master.name);
        self.use_codec(ctx);
        self.liveness_deadline = Some(ctx.now + millis(limits.idle_ms));
        match welcome.device {
            Some(device) => {
                self.device = Some(DeviceView {
                    id: device.id,
                    name: device.name,
                });
                self.ticket = None;
                self.enter_ready(ctx, &limits);
            }
            None if self.ticket.is_some() => self.send_pair(ctx),
            None => {
                // The master closes unpaired connections soon; no retry until an invite.
                self.phase_deadline = None;
                self.liveness_deadline = None;
                self.set_phase(ctx, MasterPhase::PairingRequired);
                ctx.emit(ClientEvent::PairingRequired { master: self.id });
            }
        }
    }

    pub(super) fn use_codec(&self, ctx: &mut Ctx<'_>) {
        if let (Some(conn), Some(negotiated)) = (self.conn, self.negotiated.as_ref()) {
            ctx.effects.push(Effect::UseCodec {
                master: self.id,
                conn,
                codec: negotiated.codec,
                max_body: negotiated.limits.max_body as usize,
            });
        }
    }

    /// Redeems the held invite on the current unpaired connection.
    pub(in crate::master) fn send_pair(&mut self, ctx: &mut Ctx<'_>) {
        let Some(ticket) = self.ticket.clone() else {
            return;
        };
        self.phase_deadline = Some(ctx.now + ctx.config.connect_deadline);
        self.set_phase(ctx, MasterPhase::Pairing);
        let body = ClientBody::Pair(Pair {
            invite_id: ticket.invite_id,
            code: ticket.code.code(),
            device_name: ticket.device_name,
            device_kind: protocol::DeviceKind::new(ticket.device_kind.code()),
        });
        self.send_request(
            ctx,
            Purpose::Pair,
            SubId(0),
            ctx.config.connect_deadline,
            body,
        );
    }

    pub(super) fn on_paired(&mut self, ctx: &mut Ctx<'_>, paired: Paired) {
        if paired.master_id != self.id {
            return self.enter_terminal(ctx, MasterPhase::WrongMaster);
        }
        let limits = paired.limits;
        if let Some(negotiated) = self.negotiated.as_mut() {
            negotiated.limits = limits;
            negotiated.capabilities = paired.capabilities;
        }
        self.use_codec(ctx);
        self.ticket = None;
        ctx.emit(ClientEvent::Paired {
            master: self.id,
            device: paired.device_id,
            device_name: paired.device_name.clone(),
        });
        self.device = Some(DeviceView {
            id: paired.device_id,
            name: paired.device_name,
        });
        self.enter_ready(ctx, &limits);
    }

    pub(super) fn on_pair_failed(&mut self, ctx: &mut Ctx<'_>, error: &WireError) {
        let failure = rpc_failure(error);
        if failure.code == RpcCode::Busy {
            let retry = error.retry_after_ms.map(millis);
            return self.fail_connection(ctx, retry);
        }
        self.ticket = None;
        self.phase_deadline = None;
        self.set_phase(ctx, MasterPhase::PairingRequired);
        ctx.emit(ClientEvent::PairingFailed {
            master: self.id,
            failure,
        });
    }

    pub(super) fn on_reject(&mut self, ctx: &mut Ctx<'_>, reject: &Reject) {
        let retry = reject.retry_after_ms.map(millis);
        match reject.code.reason() {
            Some(RejectReason::UnsupportedVersion) => self.enter_terminal(
                ctx,
                MasterPhase::VersionMismatch {
                    min: reject.supported.map(|range| range.min),
                    max: reject.supported.map(|range| range.max),
                },
            ),
            Some(RejectReason::Unauthorized) => self.enter_terminal(ctx, MasterPhase::Revoked),
            Some(RejectReason::WrongMaster) => self.enter_terminal(ctx, MasterPhase::WrongMaster),
            _ => self.fail_connection(ctx, retry),
        }
    }

    pub(super) fn on_goodbye(&mut self, ctx: &mut Ctx<'_>, goodbye: &Goodbye) {
        if goodbye.reason == GoodbyeReason::REVOKED {
            return self.enter_terminal(ctx, MasterPhase::Revoked);
        }
        self.fail_connection(ctx, goodbye.retry_after_ms.map(millis));
    }
}
