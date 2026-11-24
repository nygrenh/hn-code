//! One connection: handshake, bootstrap, then the multiplexed session (S3-1 §5.1).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use id_base::{DeviceId, MasterId};
use master_runtime::{MasterRuntime, RuntimeCapacities};
use observe_base::tracing::debug;
use protocol::{
    Body, Codec, Corr, FrameHeaderParts, LimitsW, MAX_BODY, ServerBody, SubId, WireCodec, WireError,
};
use runtime_base::CancellationToken;
use tokio::{sync::OwnedSemaphorePermit, task::AbortHandle};

use crate::{
    BlobReader, EndpointConfig,
    admission::{Admission, DeviceSlot},
    conn::outbound::{Limits, Outbound, SubKey},
    transport::Accepted,
    uploads::Uploads,
    wire::errors::internal,
};

pub(crate) mod bootstrap;
mod dispatch;
mod handshake;
pub(crate) mod outbound;
mod reader;
mod subs;

/// Endpoint-wide state every connection shares.
pub(crate) struct Shared {
    pub(crate) runtime: Arc<MasterRuntime>,
    pub(crate) capacities: RuntimeCapacities,
    pub(crate) config: EndpointConfig,
    pub(crate) blobs: Arc<dyn BlobReader>,
    pub(crate) uploads: Uploads,
    pub(crate) admission: Arc<Admission>,
    pub(crate) master_id: MasterId,
}

/// The pairing state of a connection.
pub(crate) struct Peer {
    pub(crate) device: Option<(DeviceId, String)>,
    pub(crate) slot: Option<DeviceSlot>,
    pub(crate) unpaired: Option<OwnedSemaphorePermit>,
}

/// One in-flight request.
pub(crate) struct Inflight {
    pub(crate) abort: Option<AbortHandle>,
    pub(crate) cancellable: bool,
    /// The sub a `Subscribe*` request reserved.
    pub(crate) sub: Option<SubId>,
}

/// One subscription slot; `key` is set once the queue opened.
pub(crate) struct SubEntry {
    pub(crate) key: Option<SubKey>,
    pub(crate) abort: Option<AbortHandle>,
}

/// State shared by the reader, the workers and the pumps of one connection.
pub(crate) struct Conn {
    pub(crate) shared: Arc<Shared>,
    pub(crate) out: Arc<Outbound>,
    pub(crate) codec: Arc<dyn Codec>,
    pub(crate) wire: WireCodec,
    pub(crate) idle_ms: u32,
    pub(crate) peer_key: [u8; 32],
    pub(crate) peer_addr: Option<IpAddr>,
    pub(crate) peer: Mutex<Peer>,
    pub(crate) inflight: Mutex<HashMap<Corr, Inflight>>,
    pub(crate) subs: Mutex<HashMap<SubId, SubEntry>>,
    /// Cancelled when this connection's device is revoked; the reader then says Goodbye.
    pub(crate) revoked: CancellationToken,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Conn {
    pub(crate) fn peer(&self) -> MutexGuard<'_, Peer> {
        lock(&self.peer)
    }

    pub(crate) fn inflight(&self) -> MutexGuard<'_, HashMap<Corr, Inflight>> {
        lock(&self.inflight)
    }

    pub(crate) fn subs(&self) -> MutexGuard<'_, HashMap<SubId, SubEntry>> {
        lock(&self.subs)
    }

    /// The id of this connection's device slot, if paired within the cap.
    pub(crate) fn slot_id(&self) -> Option<u64> {
        self.peer().slot.as_ref().map(DeviceSlot::id)
    }

    /// The paired device, if any.
    pub(crate) fn device(&self) -> Option<DeviceId> {
        self.peer().device.as_ref().map(|(device, _)| *device)
    }

    pub(crate) fn queue_actor(&self) -> work_queue::Actor {
        self.device()
            .map_or(work_queue::Actor::Master, work_queue::Actor::Device)
    }

    pub(crate) fn catalog_actor(&self) -> catalog::Actor {
        self.device()
            .map_or(catalog::Actor::Master, catalog::Actor::Device)
    }

    pub(crate) fn paired_limits(&self) -> LimitsW {
        bootstrap::paired_limits(&self.shared, self.wire, self.idle_ms)
    }

    /// Encodes a server frame.
    pub(crate) fn frame(
        &self,
        corr: Corr,
        sub: SubId,
        body: ServerBody,
    ) -> Result<Vec<u8>, protocol::Error> {
        let parts = FrameHeaderParts {
            corr,
            sub,
            ..FrameHeaderParts::default()
        };
        self.codec
            .encode(parts, &Body::Server(body), MAX_BODY)
            .map(protocol::FrameBytes::into_vec)
    }

    fn error_frame(&self, corr: Corr, error: WireError) -> Option<Vec<u8>> {
        match self.frame(corr, SubId(0), ServerBody::WireError(error)) {
            Ok(frame) => Some(frame),
            Err(encode) => {
                debug!(error = %encode, "error frame not encoded");
                self.frame(
                    corr,
                    SubId(0),
                    ServerBody::WireError(internal("error frame not encoded")),
                )
                .ok()
            }
        }
    }

    /// Answers a request that holds an in-flight slot; nothing is sent once it was cancelled.
    pub(crate) fn complete(&self, corr: Corr, result: Result<ServerBody, WireError>) {
        let frame = match result {
            Ok(body) => match self.frame(corr, SubId(0), body) {
                Ok(frame) => Some(frame),
                Err(error) => {
                    debug!(error = %error, "response not encoded");
                    self.error_frame(corr, internal("response not encoded"))
                }
            },
            Err(error) => self.error_frame(corr, error),
        };
        let mut inflight = self.inflight();
        if inflight.remove(&corr).is_some()
            && let Some(frame) = frame
        {
            self.out.push_response(frame);
        }
    }

    /// Answers a frame directly, outside the in-flight table.
    pub(crate) fn reject(&self, corr: Corr, error: WireError) {
        if let Some(frame) = self.error_frame(corr, error) {
            if corr == Corr(0) {
                self.out.push_control(frame);
            } else {
                self.out.push_response(frame);
            }
        }
    }
}

/// Serves one accepted connection until it closes or `token` is cancelled.
pub(crate) async fn serve(shared: Arc<Shared>, accepted: Accepted, token: CancellationToken) {
    let (mut reader, mut writer, peer_addr) = accepted.into_parts();
    let deadline = Instant::now() + shared.config.parts().handshake_deadline;
    let identity = shared.runtime.identity();
    let channel = tokio::select! {
        result = handshake::respond(identity, reader.as_mut(), writer.as_mut(), deadline) => result,
        () = token.cancelled() => return,
    };
    let channel = match channel {
        Ok(channel) => channel,
        Err(error) => {
            debug!(error = %error, "handshake failed");
            bootstrap::close(writer.as_mut()).await;
            return;
        }
    };
    let peer_key = *channel.peer_key().as_bytes();
    let (mut send, mut recv) = channel.into_halves();
    let revoked = CancellationToken::new();
    let Some(negotiated) = bootstrap::negotiate(
        &shared,
        reader.as_mut(),
        writer.as_mut(),
        &mut send,
        &mut recv,
        peer_key,
        peer_addr,
        &token,
        &revoked,
    )
    .await
    else {
        return;
    };
    let codec: Arc<dyn Codec> = match negotiated.codec {
        WireCodec::Postcard => Arc::new(codec_postcard::PostcardCodec),
        WireCodec::Json => Arc::new(codec_json::JsonCodec),
    };
    let parts = shared.config.parts();
    let limits = Limits {
        frames: parts.outbound_frames,
        bytes: parts.outbound_bytes,
        backlog: parts.sub_backlog_frames,
    };
    let peer = match negotiated.admitted {
        bootstrap::Admitted::Paired { device, slot } => Peer {
            device: Some((
                device.parts().device_id,
                device.parts().name.as_str().to_owned(),
            )),
            slot: Some(slot),
            unpaired: None,
        },
        bootstrap::Admitted::Unpaired { permit } => Peer {
            device: None,
            slot: None,
            unpaired: Some(permit),
        },
    };
    let conn = Arc::new(Conn {
        out: Arc::new(Outbound::new(limits, Arc::clone(&codec))),
        shared,
        codec,
        wire: negotiated.codec,
        idle_ms: negotiated.idle_ms,
        peer_key,
        peer_addr,
        peer: Mutex::new(peer),
        inflight: Mutex::new(HashMap::new()),
        subs: Mutex::new(HashMap::new()),
        revoked,
    });
    reader::run(conn, reader, writer, send, recv, token).await;
}
