//! The master's end of the helper conversation.
use crate::prelude::*;

use std::time::{Duration, Instant};

use frame_protocol::{
    self as frame, BUILD_ID, Catalog, Conversation, Endpoint, Envelope, MAX_CHUNK_BYTES,
    MAX_TEXT_BYTES, Message, PROTOCOL_VERSION, ScriptId, Sequence, TransferKind, TransferReceiver,
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use reader::FrameReader;

mod reader;

/// Absolute bound of one body transfer in either direction.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(30);

// Every source the engine accepts must fit its transfer to the helper.
const _: () = assert!(frame::MAX_SOURCE_BYTES == agent::MAX_SCRIPT_SOURCE_BYTES);
// Every listing the file port gives must fit its answer.
const _: () = assert!(frame::MAX_TREE_ENTRIES == agent::MAX_TREE_ENTRIES);

/// Speaks to one helper over a pair of pipes.
#[derive(Debug)]
pub(crate) struct Wire<R, W> {
    reader: FrameReader<R>,
    writer: W,
    /// Encoded frames not fully written yet, and how much of them is.
    outbox: Vec<u8>,
    written: usize,
    script: ScriptId,
    conversation: Conversation,
    sequence: u64,
    transfer_id: u64,
    receiver: TransferReceiver,
    /// A body that arrived whole and waits for the frame naming it.
    arrived: Option<(TransferKind, Vec<u8>)>,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Wire<R, W> {
    pub(crate) fn new(reader: R, writer: W, script: ScriptId) -> Self {
        Self {
            reader: FrameReader::new(reader),
            writer,
            outbox: Vec::new(),
            written: 0,
            script,
            conversation: Conversation::new(script, BUILD_ID.to_owned()),
            sequence: 0,
            transfer_id: 0,
            receiver: TransferReceiver::default(),
            arrived: None,
        }
    }

    /// Greets the helper and hands it the script. The caller sets the deadline.
    pub(crate) async fn start(
        &mut self,
        source: &str,
        catalog: &Catalog,
        max_output_bytes: u32,
    ) -> Result<(), Error> {
        self.send(Message::Hello {
            protocol: PROTOCOL_VERSION,
            build_id: BUILD_ID.to_owned(),
        })
        .await?;
        self.expect(&|message| matches!(message, Message::HelloAck { .. }))
            .await?;
        let catalog = frame::encode_catalog(catalog, MAX_TEXT_BYTES).map_err(protocol)?;
        self.send(Message::Run {
            source_bytes: length(source.as_bytes())?,
            catalog_bytes: length(&catalog)?,
            max_output_bytes,
            // Scripts have no file access yet.
            files: None,
        })
        .await?;
        self.send_body(TransferKind::Source, source.as_bytes())
            .await?;
        self.send_body(TransferKind::Catalog, &catalog).await?;
        self.expect(&|message| matches!(message, Message::StartupAck))
            .await
    }

    async fn expect(&mut self, wanted: &(dyn Fn(&Message) -> bool + Sync)) -> Result<(), Error> {
        if wanted(&self.receive().await?) {
            Ok(())
        } else {
            Err(script_err!(Protocol, "the helper sent an unexpected frame"))
        }
    }

    /// Sends `message`, as a chunked body when it does not fit a frame.
    ///
    /// Not cancel-safe: a dropped send leaves the conversation unusable.
    pub(crate) async fn send(&mut self, message: Message) -> Result<(), Error> {
        let envelope = self.envelope(message);
        match frame::encode(&envelope) {
            Ok(bytes) => {
                self.accept_own(&envelope)?;
                self.queue(&bytes)?;
                self.flush().await
            }
            Err(error) => {
                let kind = match envelope.message {
                    Message::Results { .. } => TransferKind::Result,
                    Message::StateResult { .. } => TransferKind::State,
                    Message::FileResult { .. } => TransferKind::File,
                    _ => return Err(protocol(error)),
                };
                let transfer = async {
                    let body = frame::encode_message(kind, &envelope.message, MAX_TEXT_BYTES)
                        .map_err(protocol)?;
                    let transfer_id = self.send_body(kind, &body).await?;
                    let reference = self.envelope(Message::Transferred { transfer_id, kind });
                    let bytes = frame::encode(&reference).map_err(protocol)?;
                    self.conversation
                        .accept_transferred(Endpoint::Master, &reference, envelope.message)
                        .map_err(protocol)?;
                    self.queue(&bytes)?;
                    self.flush().await
                };
                tokio::time::timeout(TRANSFER_TIMEOUT, transfer)
                    .await
                    .map_err(|error| script_err!(Deadline, "a transfer took too long", error))?
            }
        }
    }

    async fn send_body(&mut self, kind: TransferKind, body: &[u8]) -> Result<u64, Error> {
        let transfer_id = self.transfer_id;
        self.transfer_id = transfer_id
            .checked_add(1)
            .ok_or_else(|| script_err!(Protocol, "transfer numbers are exhausted"))?;
        self.send_small(Message::TransferStart {
            transfer_id,
            kind,
            total_bytes: length(body)?,
        })
        .await?;
        let mut offset = 0;
        // An empty body still needs its final chunk.
        for chunk in body
            .chunks(MAX_CHUNK_BYTES)
            .chain(body.is_empty().then_some(body))
        {
            let end = offset + chunk.len();
            self.send_small(Message::TransferChunk {
                transfer_id,
                offset: u32::try_from(offset)
                    .map_err(|error| script_err!(Protocol, "a transfer is too large", error))?,
                bytes: chunk.to_vec(),
                final_chunk: end == body.len(),
            })
            .await?;
            offset = end;
        }
        match self.receive().await? {
            Message::TransferAck { transfer_id: id } if id == transfer_id => Ok(transfer_id),
            _ => Err(script_err!(Protocol, "the helper did not take a transfer")),
        }
    }

    async fn send_small(&mut self, message: Message) -> Result<(), Error> {
        let envelope = self.envelope(message);
        let bytes = frame::encode(&envelope).map_err(protocol)?;
        self.accept_own(&envelope)?;
        self.queue(&bytes)?;
        self.flush().await
    }

    /// Returns the next logical message. Cancel-safe.
    pub(crate) async fn receive(&mut self) -> Result<Message, Error> {
        loop {
            self.flush().await?;
            let envelope = self.reader.frame().await?;
            if let Some(message) = self.take(envelope)? {
                return Ok(message);
            }
        }
    }

    /// Applies one frame; `None` means it only advanced a transfer.
    fn take(&mut self, envelope: Envelope) -> Result<Option<Message>, Error> {
        if let Message::Transferred { kind, .. } = envelope.message {
            let (_, body) = self
                .arrived
                .take()
                .filter(|(arrived, _)| *arrived == kind)
                .ok_or_else(|| script_err!(Protocol, "the helper named an unknown transfer"))?;
            let message = frame::decode_message(kind, &body, MAX_TEXT_BYTES).map_err(protocol)?;
            self.conversation
                .accept_transferred(Endpoint::Helper, &envelope, message.clone())
                .map_err(protocol)?;
            return Ok(Some(message));
        }
        self.conversation
            .accept(Endpoint::Helper, &envelope)
            .map_err(protocol)?;
        match envelope.message {
            Message::TransferStart {
                transfer_id,
                kind,
                total_bytes,
            } => {
                let deadline = Instant::now() + TRANSFER_TIMEOUT;
                self.receiver
                    .begin(
                        transfer_id,
                        kind,
                        total_bytes as usize,
                        MAX_TEXT_BYTES,
                        deadline,
                    )
                    .map_err(protocol)?;
                Ok(None)
            }
            Message::TransferChunk {
                transfer_id,
                offset,
                bytes,
                final_chunk,
            } => {
                let whole = self
                    .receiver
                    .push(transfer_id, offset as usize, &bytes, final_chunk)
                    .map_err(protocol)?;
                if whole.is_some() {
                    self.arrived = whole;
                    let ack = self.envelope(Message::TransferAck { transfer_id });
                    let bytes = frame::encode(&ack).map_err(protocol)?;
                    self.accept_own(&ack)?;
                    self.queue(&bytes)?;
                }
                Ok(None)
            }
            message => Ok(Some(message)),
        }
    }

    fn envelope(&self, message: Message) -> Envelope {
        Envelope {
            script_id: self.script,
            sequence: Sequence(self.sequence),
            phase: self.conversation.phase(),
            message,
        }
    }

    fn accept_own(&mut self, envelope: &Envelope) -> Result<(), Error> {
        self.conversation
            .accept(Endpoint::Master, envelope)
            .map_err(protocol)
    }

    fn queue(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.outbox.extend_from_slice(bytes);
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| script_err!(Protocol, "frame numbers are exhausted"))?;
        Ok(())
    }

    /// Writes what is queued. Cancel-safe.
    async fn flush(&mut self) -> Result<(), Error> {
        while let Some(rest) = self.outbox.get(self.written..).filter(|r| !r.is_empty()) {
            let count =
                self.writer.write(rest).await.map_err(|error| {
                    script_err!(HelperLost, "cannot write to the helper", error)
                })?;
            if count == 0 {
                return Err(script_err!(HelperLost, "the helper closed its input"));
            }
            self.written += count;
        }
        self.outbox.clear();
        self.written = 0;
        self.writer
            .flush()
            .await
            .map_err(|error| script_err!(HelperLost, "cannot write to the helper", error))
    }
}

fn length(bytes: &[u8]) -> Result<u32, Error> {
    u32::try_from(bytes.len())
        .map_err(|error| script_err!(Protocol, "a transfer is too large", error))
}

fn protocol(error: frame::Error) -> Error {
    script_err!(Protocol, "the helper conversation broke its rules", error)
}
