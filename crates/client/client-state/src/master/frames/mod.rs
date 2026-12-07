//! Inbound frames: bootstrap, correlated replies, and pushes by subscription.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use protocol::{Body, Corr, Decoded, FrameFlags, FrameHeader, Kind, KindClass, ServerBody, SubId};

use super::{Ctx, MasterState};
use crate::machine::ConnectionId;
use crate::subscriptions::Target;
use crate::view::{ClientEvent, IntentFailure, ProtocolViolation};
use crate::wire::inbound::rpc_failure;

pub(super) const fn millis(millis: u32) -> Duration {
    Duration::from_millis(millis as u64)
}

pub(super) fn kind_name(kind: Kind) -> String {
    kind.to_string()
}

mod bootstrap;
mod pushes;
mod replies;

impl MasterState {
    pub(crate) fn on_frame(&mut self, ctx: &mut Ctx<'_>, conn: ConnectionId, frame: Decoded) {
        if self.conn != Some(conn) {
            return;
        }
        // Any inbound frame proves the link is alive (S3-2 §5.6).
        if let Some(limits) = self.negotiated.as_ref().map(|negotiated| negotiated.limits) {
            self.liveness_deadline = Some(ctx.now + millis(limits.idle_ms));
        }
        match frame {
            Decoded::Known {
                header,
                body: Body::Server(body),
            } => self.on_server_body(ctx, header, body),
            Decoded::Known { header, .. } => self.violation(
                ctx,
                ProtocolViolation::UnexpectedFrame {
                    kind: kind_name(header.kind),
                },
            ),
            Decoded::Unknown { header, .. } => self.on_unknown_kind(ctx, header),
            Decoded::BodyError { header, .. } => self.on_body_error(ctx, header),
        }
        self.pump(ctx);
    }

    fn on_server_body(&mut self, ctx: &mut Ctx<'_>, header: FrameHeader, body: ServerBody) {
        match body {
            ServerBody::Welcome(welcome) => return self.on_welcome(ctx, welcome),
            ServerBody::Reject(reject) => return self.on_reject(ctx, &reject),
            ServerBody::Goodbye(goodbye) => return self.on_goodbye(ctx, &goodbye),
            _ => {}
        }
        if self.negotiated.is_none() {
            self.violation(
                ctx,
                ProtocolViolation::UnexpectedFrame {
                    kind: kind_name(header.kind),
                },
            );
            return self.fail_connection(ctx, None);
        }
        let class = header.kind.info().map(|info| info.class);
        match class {
            Some(KindClass::Response | KindClass::Error) => {
                self.on_correlated(ctx, header, body);
            }
            Some(KindClass::Push(_)) if header.corr != Corr(0) => {
                // Corr is only ever on a response; drop the frame, never route it.
                self.violation(
                    ctx,
                    ProtocolViolation::PushWithCorr {
                        corr: header.corr.0,
                        kind: kind_name(header.kind),
                    },
                );
            }
            Some(KindClass::Push(_)) => self.on_push(ctx, header, body),
            _ => self.violation(
                ctx,
                ProtocolViolation::UnexpectedFrame {
                    kind: kind_name(header.kind),
                },
            ),
        }
    }

    fn on_unknown_kind(&mut self, ctx: &mut Ctx<'_>, header: FrameHeader) {
        if header.corr != Corr(0) {
            let Some(pending) = self.corr.take(header.corr) else {
                return self.violation(
                    ctx,
                    ProtocolViolation::UnexpectedCorr {
                        corr: header.corr.0,
                        kind: kind_name(header.kind),
                    },
                );
            };
            return self.on_wrong_kind(ctx, header.corr, pending, header.kind);
        }
        if !header.flags.contains(FrameFlags::MUST_UNDERSTAND) {
            return;
        }
        // An unknown must-understand push ends that sub locally (S3-2 §6.2).
        if let Some(target) = self.subs.drop_sub(header.sub) {
            self.subs.unwant(target);
            self.fail_feed(target, IntentFailure::MasterUnavailable);
            if let Target::Session(session) = target {
                self.detach_session(ctx, session);
            }
        }
        ctx.emit(ClientEvent::UpgradeRequiredByFrame {
            master: self.id,
            kind: header.kind.get(),
        });
    }

    fn on_body_error(&mut self, ctx: &mut Ctx<'_>, header: FrameHeader) {
        self.violation(
            ctx,
            ProtocolViolation::MalformedBody {
                kind: kind_name(header.kind),
            },
        );
        if header.corr != Corr(0) {
            if let Some(pending) = self.corr.take(header.corr) {
                self.fail_pending(ctx, pending, IntentFailure::MalformedResponse);
            }
            return;
        }
        if header.sub == SubId(0) {
            return;
        }
        // A lost durable frame must not pass unnoticed: resync from cursors.
        let durable = header.kind.info().is_some_and(|info| {
            matches!(
                info.class,
                KindClass::Push(protocol::PushClass::Durable | protocol::PushClass::Control)
            )
        });
        if durable {
            self.fail_connection(ctx, None);
        }
    }
}
