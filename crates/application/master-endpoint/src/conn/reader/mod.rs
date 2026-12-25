//! The connection's read side: decode, error frames, heartbeat, idle and unpaired deadlines,
//! the in-flight cap and request routing (S3-2 §3.0, §5.6, §7.1).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use id_base::SessionId;
use observe_base::tracing::debug;
use protocol::{
    BusyScope, CancelRequest, ClientBody, Corr, DecodeContext, Decoded, Direction, ErrorDetail,
    FrameHeader, Goodbye, GoodbyeReason, InvalidFrameReason, MAX_BODY, NotFoundEntity, Pong,
    ServerBody, SubId, SubscriptionErrorReason, UNPAIRED_MAX_BODY, Unsubscribed,
};
use runtime_base::CancellationToken;
use secure_channel::{RecvHalf, SendHalf};
use tokio::{sync::watch, task::JoinSet};

use crate::{
    conn::{Conn, Inflight, SubEntry, bootstrap, dispatch, subs},
    transport::{RawReader, RawWriter, RecvOutcome},
    wire::{
        errors::{local, malformed_request},
        outbound::millis,
    },
};

/// Why the read loop stopped.
enum Exit {
    /// Close with this `Goodbye`.
    Goodbye(GoodbyeReason, &'static str, Option<u32>),
    /// Close without a frame of ours (peer left, peer said goodbye, writer failed).
    Quiet,
}

/// The per-session order of mutations from this connection (S3-2 §3.0 O1).
pub(crate) struct Order {
    pub(crate) previous: Option<watch::Receiver<bool>>,
    pub(crate) done: watch::Sender<bool>,
}

struct Reader {
    conn: Arc<Conn>,
    workers: JoinSet<()>,
    order: HashMap<SessionId, watch::Receiver<bool>>,
    invalid: VecDeque<Instant>,
}

/// Runs the connection after `Welcome` until it closes, then drains and joins everything.
pub(crate) async fn run(
    conn: Arc<Conn>,
    mut transport: Box<dyn RawReader>,
    writer: Box<dyn RawWriter>,
    send: SendHalf,
    mut recv: RecvHalf,
    token: CancellationToken,
) {
    let parts = conn.shared.config.parts().clone();
    let writer_task = tokio::spawn(write(
        Arc::clone(&conn.out),
        send,
        writer,
        parts.write_deadline,
    ));
    let idle = Duration::from_millis(u64::from(conn.idle_ms));
    let unpaired_deadline = Instant::now() + parts.unpaired_deadline;
    let mut reader = Reader {
        conn: Arc::clone(&conn),
        workers: JoinSet::new(),
        order: HashMap::new(),
        invalid: VecDeque::new(),
    };
    let mut idle_deadline = Instant::now() + idle;
    let closed = conn.out.closed().clone();
    let exit = loop {
        let unpaired = conn.device().is_none();
        let deadline = if unpaired {
            idle_deadline.min(unpaired_deadline)
        } else {
            idle_deadline
        };
        tokio::select! {
            biased;
            () = token.cancelled() => {
                break Exit::Goodbye(GoodbyeReason::SHUTDOWN, "master is shutting down", Some(1_000));
            }
            () = conn.revoked.cancelled() => {
                break Exit::Goodbye(GoodbyeReason::REVOKED, "device was revoked", None);
            }
            () = closed.cancelled() => break Exit::Quiet,
            Some(_joined) = reader.workers.join_next(), if !reader.workers.is_empty() => {}
            received = transport.recv_until(deadline) => match received {
                RecvOutcome::Message(message) => {
                    idle_deadline = Instant::now() + idle;
                    let Ok(plaintext) = recv.decrypt(message.as_bytes()) else {
                        break Exit::Quiet;
                    };
                    if let Some(exit) = reader.handle(&plaintext) {
                        break exit;
                    }
                }
                RecvOutcome::Closed => break Exit::Quiet,
                RecvOutcome::TimedOut => {
                    let now = Instant::now();
                    if conn.device().is_none() && now >= unpaired_deadline {
                        break Exit::Quiet;
                    }
                    if now >= idle_deadline {
                        break Exit::Goodbye(GoodbyeReason::IDLE, "connection was idle", None);
                    }
                }
            },
        }
    };
    let goodbye = match exit {
        Exit::Goodbye(reason, message, retry_after_ms) => conn
            .frame(
                Corr(0),
                SubId(0),
                ServerBody::Goodbye(Goodbye {
                    reason,
                    message: message.to_owned(),
                    retry_after_ms,
                }),
            )
            .ok(),
        Exit::Quiet => None,
    };
    conn.out.finish(goodbye);
    reader.workers.shutdown().await;
    let mut writer_task = writer_task;
    if tokio::time::timeout(parts.drain_deadline, &mut writer_task)
        .await
        .is_err()
    {
        writer_task.abort();
        if let Err(error) = writer_task.await {
            debug!(error = %error, "writer aborted at the drain deadline");
        }
    }
    conn.out.writer_stopped();
}

async fn write(
    out: Arc<crate::conn::outbound::Outbound>,
    mut send: SendHalf,
    mut writer: Box<dyn RawWriter>,
    deadline: Duration,
) {
    while let Some(outgoing) = out.next().await {
        let sent = bootstrap::transmit(
            writer.as_mut(),
            &mut send,
            outgoing.bytes,
            Instant::now() + deadline,
        )
        .await;
        if !sent || outgoing.last {
            break;
        }
    }
    out.writer_stopped();
    bootstrap::close(writer.as_mut()).await;
}

impl Reader {
    fn handle(&mut self, plaintext: &[u8]) -> Option<Exit> {
        let max_body = if self.conn.device().is_some() {
            MAX_BODY
        } else {
            UNPAIRED_MAX_BODY
        };
        let context = DecodeContext {
            direction: Direction::ClientToServer,
            max_body,
        };
        match self.conn.codec.decode(plaintext, context) {
            Err(error) => {
                debug!(error = %error, "unreadable frame header");
                Some(Exit::Goodbye(
                    GoodbyeReason::PROTOCOL_ERROR,
                    "unreadable frame header",
                    None,
                ))
            }
            Ok(Decoded::Unknown { header, .. }) => {
                self.conn.reject(
                    header.corr,
                    local(
                        &ErrorDetail::UnsupportedMessage { kind: header.kind },
                        "unsupported message kind",
                        None,
                    ),
                );
                None
            }
            Ok(Decoded::BodyError { header, reason }) => {
                let detail = reason.to_detail();
                let frame_error = matches!(detail, ErrorDetail::InvalidFrame { .. });
                self.conn
                    .reject(header.corr, local(&detail, "frame body was rejected", None));
                frame_error.then(|| self.count_invalid()).flatten()
            }
            Ok(Decoded::Known {
                header,
                body: protocol::Body::Client(body),
            }) => self.route(header, body),
            Ok(Decoded::Known { header, .. }) => {
                self.invalid_frame(header.corr, InvalidFrameReason::UNEXPECTED_KIND)
            }
        }
    }

    fn invalid_frame(&mut self, corr: Corr, reason: InvalidFrameReason) -> Option<Exit> {
        self.conn.reject(
            corr,
            local(&ErrorDetail::InvalidFrame { reason }, "invalid frame", None),
        );
        self.count_invalid()
    }

    /// The 8-in-60-seconds rule for `invalid_frame` errors.
    fn count_invalid(&mut self) -> Option<Exit> {
        let parts = self.conn.shared.config.parts();
        let now = Instant::now();
        self.invalid.push_back(now);
        while self
            .invalid
            .front()
            .is_some_and(|first| now.saturating_duration_since(*first) > parts.invalid_frame_window)
        {
            self.invalid.pop_front();
        }
        (self.invalid.len() >= parts.invalid_frame_limit).then_some(Exit::Goodbye(
            GoodbyeReason::PROTOCOL_ERROR,
            "too many invalid frames",
            None,
        ))
    }

    fn route(&mut self, header: FrameHeader, body: ClientBody) -> Option<Exit> {
        let corr = header.corr;
        match body {
            ClientBody::Ping(ping) => {
                let pong = Pong {
                    nonce: ping.nonce,
                    server_time_ms: time_base::Timestamp::now().map(millis).unwrap_or_default(),
                };
                if let Ok(frame) = self.conn.frame(corr, SubId(0), ServerBody::Pong(pong)) {
                    self.conn.out.push_control(frame);
                }
                return None;
            }
            ClientBody::Goodbye(_) => return Some(Exit::Quiet),
            ClientBody::CancelRequest(cancel) => {
                self.cancel(cancel);
                return None;
            }
            ClientBody::Hello(_) => {
                return self.invalid_frame(corr, InvalidFrameReason::UNEXPECTED_KIND);
            }
            _ => {}
        }
        let paired = self.conn.device().is_some();
        if !paired && !matches!(body, ClientBody::Pair(_)) {
            self.conn.reject(
                corr,
                local(&ErrorDetail::PairingRequired, "pairing required", None),
            );
            return None;
        }
        if corr == Corr(0) {
            self.conn.reject(corr, malformed_request("corr"));
            return None;
        }
        if let ClientBody::Unsubscribe(unsubscribe) = body {
            self.unsubscribe(corr, unsubscribe.target_sub);
            return None;
        }
        let parts = self.conn.shared.config.parts();
        {
            let inflight = self.conn.inflight();
            if inflight.contains_key(&corr) {
                drop(inflight);
                self.conn.reject(corr, malformed_request("corr"));
                return None;
            }
            if inflight.len() >= parts.max_inflight {
                drop(inflight);
                self.conn.reject(
                    corr,
                    local(
                        &ErrorDetail::Busy {
                            scope: BusyScope::CONNECTION_INFLIGHT,
                        },
                        "too many requests in flight",
                        Some(100),
                    ),
                );
                return None;
            }
        }
        let subscribe = matches!(
            body,
            ClientBody::SubscribeSession(_)
                | ClientBody::SubscribeSessionList(_)
                | ClientBody::SubscribeQueue(_)
                | ClientBody::SubscribeAttention(_)
        );
        if subscribe && !self.reserve_sub(corr, header.sub) {
            return None;
        }
        self.conn.inflight().insert(
            corr,
            Inflight {
                abort: None,
                cancellable: is_read(&body),
                sub: subscribe.then_some(header.sub),
            },
        );
        let conn = Arc::clone(&self.conn);
        let abort = match body {
            ClientBody::SubscribeSession(subscribe) => self
                .workers
                .spawn(subs::session(conn, corr, header.sub, subscribe)),
            ClientBody::SubscribeSessionList(subscribe) => self
                .workers
                .spawn(subs::session_list(conn, corr, header.sub, subscribe)),
            ClientBody::SubscribeQueue(subscribe) => self
                .workers
                .spawn(subs::queue(conn, corr, header.sub, subscribe)),
            ClientBody::SubscribeAttention(subscribe) => self
                .workers
                .spawn(subs::attention(conn, corr, header.sub, subscribe)),
            body => {
                let order = session_of(&body).map(|session| self.order(session));
                self.workers.spawn(dispatch::run(conn, corr, body, order))
            }
        };
        if let Some(entry) = self.conn.inflight().get_mut(&corr) {
            entry.abort = Some(abort.clone());
        }
        if subscribe && let Some(entry) = self.conn.subs().get_mut(&header.sub) {
            entry.abort = Some(abort);
        }
        None
    }

    fn order(&mut self, session: SessionId) -> Order {
        if self.order.len() > 64 {
            self.order
                .retain(|_, done| !*done.borrow() && done.has_changed().is_ok());
        }
        let (done, receiver) = watch::channel(false);
        let previous = self.order.insert(session, receiver);
        Order { previous, done }
    }

    fn reserve_sub(&mut self, corr: Corr, sub: SubId) -> bool {
        if sub == SubId(0) {
            self.conn.reject(corr, malformed_request("sub"));
            return false;
        }
        let mut subs = self.conn.subs();
        let refused = if subs.contains_key(&sub) {
            Some(SubscriptionErrorReason::DUPLICATE_SUB)
        } else if subs.len() >= self.conn.shared.config.parts().max_subscriptions {
            Some(SubscriptionErrorReason::TOO_MANY)
        } else {
            subs.insert(
                sub,
                SubEntry {
                    key: None,
                    abort: None,
                },
            );
            None
        };
        drop(subs);
        if let Some(reason) = refused {
            self.conn.reject(
                corr,
                local(
                    &ErrorDetail::SubscriptionError { reason },
                    "subscription refused",
                    None,
                ),
            );
            return false;
        }
        true
    }

    fn unsubscribe(&mut self, corr: Corr, target: SubId) {
        let entry = self.conn.subs().remove(&target);
        let Some(entry) = entry else {
            self.conn.reject(
                corr,
                local(
                    &ErrorDetail::NotFound {
                        entity: NotFoundEntity::SUBSCRIPTION,
                    },
                    "subscription not found",
                    None,
                ),
            );
            return;
        };
        if let Some(abort) = entry.abort {
            abort.abort();
        }
        if let Some(key) = entry.key {
            self.conn.out.remove(key);
        }
        if let Ok(frame) = self.conn.frame(
            corr,
            SubId(0),
            ServerBody::Unsubscribed(Unsubscribed { target_sub: target }),
        ) {
            self.conn.out.push_response(frame);
        }
    }

    fn cancel(&mut self, cancel: CancelRequest) {
        let mut inflight = self.conn.inflight();
        let cancellable = inflight
            .get(&cancel.target)
            .is_some_and(|entry| entry.cancellable);
        if !cancellable {
            return;
        }
        let Some(entry) = inflight.remove(&cancel.target) else {
            return;
        };
        drop(inflight);
        if let Some(abort) = entry.abort {
            abort.abort();
        }
        if let Some(sub) = entry.sub {
            self.conn.subs().remove(&sub);
        }
        self.conn.reject(
            cancel.target,
            local(&ErrorDetail::Cancelled, "request cancelled", None),
        );
    }
}

/// Reads may be cancelled; a routed mutation always answers.
fn is_read(body: &ClientBody) -> bool {
    matches!(
        body,
        ClientBody::GetMasterInfo(_)
            | ClientBody::ListInvites(_)
            | ClientBody::ListDevices(_)
            | ClientBody::ListProjects(_)
            | ClientBody::ListSessions(_)
            | ClientBody::SearchSessions(_)
            | ClientBody::GetSession(_)
            | ClientBody::GetSessionPolicy(_)
            | ClientBody::GetSessionDefaults(_)
            | ClientBody::GetProjectEnvironment(_)
            | ClientBody::InspectEnvironment(_)
            | ClientBody::ListProfiles(_)
            | ClientBody::ListModels(_)
            | ClientBody::ListLocalModels(_)
            | ClientBody::ProbeLocalModels(_)
            | ClientBody::ListQueue(_)
            | ClientBody::GetWorkItem(_)
            | ClientBody::ListApprovals(_)
            | ClientBody::ReadToolArgs(_)
            | ClientBody::ReadChildren(_)
            | ClientBody::ReadScripts(_)
            | ClientBody::ReadOpenScript(_)
            | ClientBody::ReadBlob(_)
            | ClientBody::ListScratch(_)
            | ClientBody::ReadScratch(_)
            | ClientBody::SubscribeSession(_)
            | ClientBody::SubscribeSessionList(_)
            | ClientBody::SubscribeQueue(_)
            | ClientBody::SubscribeAttention(_)
    )
}

/// The session of a session-scoped mutation, which keeps receive order.
fn session_of(body: &ClientBody) -> Option<SessionId> {
    match body {
        ClientBody::EnqueueTurn(body) => Some(body.session_id),
        ClientBody::Stop(body) => Some(body.session_id),
        ClientBody::RenameSession(body) => Some(body.session_id),
        ClientBody::EnqueueExecute(body) => Some(body.session_id),
        ClientBody::RespondApproval(body) => Some(body.session_id),
        ClientBody::RespondPlan(body) => Some(body.session_id),
        ClientBody::RespondSummaryChoice(body) => Some(body.session_id),
        ClientBody::EnqueueRegenerate(body) => Some(body.session_id),
        ClientBody::EnqueueEditAndResend(body) => Some(body.session_id),
        ClientBody::EnqueueRetry(body) => Some(body.session_id),
        ClientBody::EnqueueSetActiveBranch(body) => Some(body.session_id),
        ClientBody::EnqueueSummarise(body) => Some(body.session_id),
        ClientBody::EnqueueSelectContextRoot(body) => Some(body.session_id),
        ClientBody::EnqueueSetPolicy(body) => Some(body.session_id),
        ClientBody::EnqueueGenerateTitle(body) => Some(body.session_id),
        ClientBody::MoveQueueItem(body) => Some(body.session_id),
        ClientBody::ReplaceQueueItem(body) => Some(body.session_id),
        ClientBody::SetQueueItemOptions(body) => Some(body.session_id),
        ClientBody::CancelQueueItem(body) => Some(body.session_id),
        ClientBody::ArchiveSession(body) => Some(body.session_id),
        ClientBody::UnarchiveSession(body) => Some(body.session_id),
        ClientBody::DeleteSession(body) => Some(body.session_id),
        ClientBody::PutBlobBegin(body) => Some(body.session_id),
        _ => None,
    }
}
