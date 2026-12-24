use crate::prelude::*;

use std::{
    io::{Read, Write},
    time::{Duration, Instant},
};

use frame_protocol::{
    self as frame, Catalog, Conversation, Endpoint, Envelope, FilesStart, Message, ScriptId,
    Sequence, TransferKind, TransferReceiver,
};

const TRANSFER_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) struct Wire<R, W> {
    reader: R,
    writer: W,
    script: ScriptId,
    conversation: Conversation,
    next: u64,
    transfer_id: u64,
    request_id: u64,
    waited: Duration,
}

/// What the master hands over to run.
pub(crate) struct Input {
    pub(crate) source: String,
    pub(crate) catalog: Catalog,
    pub(crate) max_output_bytes: u32,
    /// The folders of the script; `None` when it has no file access.
    pub(crate) files: Option<FilesStart>,
}

impl<R: Read, W: Write> Wire<R, W> {
    pub(crate) fn connect(mut reader: R, writer: W) -> Result<Self, Error> {
        let hello = frame::read_frame(&mut reader).map_err(protocol)?;
        let script = hello.script_id;
        let mut conversation = Conversation::new(script, frame::BUILD_ID.to_owned());
        conversation
            .accept(Endpoint::Master, &hello)
            .map_err(protocol)?;
        let mut wire = Self {
            reader,
            writer,
            script,
            conversation,
            next: 0,
            transfer_id: 0,
            request_id: 0,
            waited: Duration::ZERO,
        };
        wire.send(Message::HelloAck {
            protocol: frame::PROTOCOL_VERSION,
            build_id: frame::BUILD_ID.to_owned(),
        })?;
        Ok(wire)
    }

    pub(crate) fn run_input(&mut self) -> Result<Input, Error> {
        let Message::Run {
            source_bytes,
            catalog_bytes,
            max_output_bytes,
            files,
        } = self.receive()?
        else {
            return Err(host_err!(Protocol, "missing run input"));
        };
        let (source_kind, source) = self.receive_raw()?;
        let (catalog_kind, raw_catalog) = self.receive_raw()?;
        if source_kind != TransferKind::Source
            || source.len() != source_bytes as usize
            || catalog_kind != TransferKind::Catalog
            || raw_catalog.len() != catalog_bytes as usize
        {
            return Err(host_err!(Protocol, "run input transfer mismatch"));
        }
        let source = String::from_utf8(source)
            .map_err(|error| host_err!(Protocol, "invalid source utf-8", error))?;
        let catalog =
            frame::decode_catalog(&raw_catalog, frame::MAX_TEXT_BYTES).map_err(protocol)?;
        self.send(Message::StartupAck)?;
        Ok(Input {
            source,
            catalog,
            max_output_bytes,
            files,
        })
    }

    /// Returns a number for the next request about state or files.
    pub(crate) const fn request_id(&mut self) -> u64 {
        self.request_id += 1;
        self.request_id
    }

    pub(crate) fn send(&mut self, message: Message) -> Result<(), Error> {
        let envelope = self.envelope(message);
        match frame::encode(&envelope) {
            Ok(bytes) => {
                self.conversation
                    .accept(Endpoint::Helper, &envelope)
                    .map_err(protocol)?;
                self.write(&bytes)
            }
            Err(error) => {
                let kind = match envelope.message {
                    Message::Call { .. } | Message::Blocked { .. } => TransferKind::Args,
                    Message::State { .. } => TransferKind::State,
                    Message::File { .. } => TransferKind::File,
                    _ => return Err(protocol(error)),
                };
                self.send_transferred(kind, envelope.message)
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.writer
            .write_all(bytes)
            .and_then(|()| self.writer.flush())
            .map_err(|error| host_err!(Io, "cannot write helper frame", error))?;
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| host_err!(Protocol, "helper sequence exhausted"))?;
        Ok(())
    }

    fn envelope(&self, message: Message) -> Envelope {
        Envelope {
            script_id: self.script,
            sequence: Sequence(self.next),
            phase: self.conversation.phase(),
            message,
        }
    }

    fn send_transferred(&mut self, kind: TransferKind, message: Message) -> Result<(), Error> {
        let bytes =
            frame::encode_message(kind, &message, frame::MAX_TEXT_BYTES).map_err(protocol)?;
        let id = self.transfer_id;
        self.transfer_id = id
            .checked_add(1)
            .ok_or_else(|| host_err!(Protocol, "transfer sequence exhausted"))?;
        let total_bytes = u32::try_from(bytes.len())
            .map_err(|error| host_err!(Protocol, "transfer too large", error))?;
        self.send(Message::TransferStart {
            transfer_id: id,
            kind,
            total_bytes,
        })?;
        let mut offset = 0;
        let deadline = Instant::now() + TRANSFER_TIMEOUT;
        for chunk in bytes.chunks(frame::MAX_CHUNK_BYTES) {
            if Instant::now() >= deadline {
                return Err(host_err!(Protocol, "transfer deadline expired"));
            }
            let end = offset + chunk.len();
            self.send(Message::TransferChunk {
                transfer_id: id,
                offset: offset as u32,
                bytes: chunk.to_vec(),
                final_chunk: end == bytes.len(),
            })?;
            offset = end;
        }
        let Message::TransferAck { transfer_id } = self.receive()? else {
            return Err(host_err!(Protocol, "missing transfer acknowledgment"));
        };
        if transfer_id != id || Instant::now() >= deadline {
            return Err(host_err!(Protocol, "invalid transfer acknowledgment"));
        }
        let envelope = self.envelope(Message::Transferred {
            transfer_id: id,
            kind,
        });
        let encoded = frame::encode(&envelope).map_err(protocol)?;
        self.conversation
            .accept_transferred(Endpoint::Helper, &envelope, message)
            .map_err(protocol)?;
        self.write(&encoded)
    }

    pub(crate) fn receive(&mut self) -> Result<Message, Error> {
        let envelope = self.read()?;
        if let Message::TransferStart { .. } = envelope.message {
            let (kind, bytes) = self.transfer(envelope)?;
            let logical =
                frame::decode_message(kind, &bytes, frame::MAX_TEXT_BYTES).map_err(protocol)?;
            let reference = self.read()?;
            self.conversation
                .accept_transferred(Endpoint::Master, &reference, logical.clone())
                .map_err(protocol)?;
            return Ok(logical);
        }
        self.accept(envelope)
    }

    fn read(&mut self) -> Result<Envelope, Error> {
        let started = Instant::now();
        let frame = frame::read_frame(&mut self.reader).map_err(protocol);
        self.waited += started.elapsed();
        frame
    }

    /// Returns the total time spent waiting for the master.
    pub(crate) const fn waited(&self) -> Duration {
        self.waited
    }

    fn accept(&mut self, envelope: Envelope) -> Result<Message, Error> {
        self.conversation
            .accept(Endpoint::Master, &envelope)
            .map_err(protocol)?;
        if matches!(envelope.message, Message::Abort { .. }) {
            self.send(Message::AbortAck)?;
            return Err(host_err!(Aborted, "script aborted by master"));
        }
        Ok(envelope.message)
    }

    fn receive_raw(&mut self) -> Result<(TransferKind, Vec<u8>), Error> {
        let envelope = self.read()?;
        self.transfer(envelope)
    }

    fn transfer(&mut self, initial: Envelope) -> Result<(TransferKind, Vec<u8>), Error> {
        let Message::TransferStart {
            transfer_id,
            kind,
            total_bytes,
        } = self.accept(initial)?
        else {
            return Err(host_err!(Protocol, "expected transfer header"));
        };
        let mut receiver = TransferReceiver::default();
        receiver
            .begin(
                transfer_id,
                kind,
                total_bytes as usize,
                frame::MAX_TEXT_BYTES,
                Instant::now() + TRANSFER_TIMEOUT,
            )
            .map_err(protocol)?;
        loop {
            let envelope = self.read()?;
            let Message::TransferChunk {
                transfer_id: chunk_id,
                offset,
                bytes,
                final_chunk,
            } = self.accept(envelope)?
            else {
                return Err(host_err!(Protocol, "expected transfer chunk"));
            };
            if let Some(result) = receiver
                .push(chunk_id, offset as usize, &bytes, final_chunk)
                .map_err(protocol)?
            {
                self.send(Message::TransferAck { transfer_id })?;
                return Ok(result);
            }
        }
    }
}

fn protocol(error: frame::Error) -> Error {
    host_err!(Protocol, "invalid helper frame", error)
}
