//! A helper endpoint that says whatever a test tells it to.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use frame_protocol::{
    BUILD_ID, Envelope, MAX_TEXT_BYTES, Message, PROTOCOL_VERSION, Phase, ScriptId, Sequence,
    decode, encode,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

pub(super) const SCRIPT: ScriptId = ScriptId([9; 16]);

pub(super) struct Peer {
    pipe: DuplexStream,
    sequence: u64,
}

impl Peer {
    pub(super) fn new(pipe: DuplexStream) -> Self {
        Self { pipe, sequence: 0 }
    }

    /// Sends `message` in `phase`, whether or not the protocol allows it.
    pub(super) async fn send(&mut self, phase: Phase, message: Message) {
        let envelope = Envelope {
            script_id: SCRIPT,
            sequence: Sequence(self.sequence),
            phase,
            message,
        };
        self.sequence += 1;
        // The master may already have hung up.
        self.pipe
            .write_all(&encode(&envelope).unwrap())
            .await
            .unwrap_or_default();
    }

    pub(super) async fn raw(&mut self, bytes: &[u8]) {
        self.pipe.write_all(bytes).await.unwrap_or_default();
    }

    /// Reads one frame of the master, or `None` when it hung up.
    pub(super) async fn receive(&mut self) -> Option<Message> {
        let mut bytes = vec![0; 4];
        self.pipe.read_exact(&mut bytes).await.ok()?;
        let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        bytes.resize(4 + length, 0);
        self.pipe.read_exact(&mut bytes[4..]).await.ok()?;
        Some(decode(&bytes).unwrap().message)
    }

    /// Plays an honest helper up to the first moment of computing.
    pub(super) async fn reach_compute(&mut self) {
        assert!(matches!(self.receive().await, Some(Message::Hello { .. })));
        self.send(
            Phase::Launch,
            Message::HelloAck {
                protocol: PROTOCOL_VERSION,
                build_id: BUILD_ID.to_owned(),
            },
        )
        .await;
        assert!(matches!(self.receive().await, Some(Message::Run { .. })));
        for _ in 0..2 {
            let mut body = Vec::new();
            loop {
                match self.receive().await.unwrap() {
                    Message::TransferStart { .. } => {}
                    Message::TransferChunk {
                        transfer_id,
                        bytes,
                        final_chunk,
                        ..
                    } => {
                        body.extend(bytes);
                        assert!(body.len() <= MAX_TEXT_BYTES);
                        if final_chunk {
                            self.send(Phase::Launch, Message::TransferAck { transfer_id })
                                .await;
                            break;
                        }
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
        self.send(Phase::Launch, Message::StartupAck).await;
        self.send(Phase::Check, Message::ComputeReady).await;
        assert!(matches!(
            self.receive().await,
            Some(Message::ComputeStart { .. })
        ));
    }
}
