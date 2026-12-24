use crate::prelude::*;

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Phase {
    Launch,
    Check,
    Compute,
    Suspension,
    End,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Endpoint {
    Master,
    Helper,
}

#[derive(Debug)]
pub struct Conversation {
    script_id: ScriptId,
    build_id: String,
    phase: Phase,
    next_master: u64,
    next_helper: u64,
    stage: Stage,
    source_len: usize,
    catalog_len: usize,
    input_received: [bool; 2],
    master_transfer: Option<Transfer>,
    helper_transfer: Option<Transfer>,
    pending: BTreeSet<u64>,
    last_call: Option<u64>,
    /// What the suspended helper waits for, unless it waits for calls.
    request: Option<Request>,
    last_request: Option<u64>,
}

/// A request with its id. A helper has one at a time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Request {
    State(u64),
    File(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Hello,
    HelloAck,
    Run,
    Startup,
    Check,
    Ready,
    Running,
    Waiting,
    Resume,
    TerminalAck,
    AbortAck,
    Closed,
}

#[derive(Debug)]
struct Transfer {
    id: u64,
    kind: TransferKind,
    total: usize,
    received: usize,
    complete: bool,
    acknowledged: bool,
}

impl Conversation {
    pub fn new(script_id: ScriptId, build_id: String) -> Self {
        Self {
            script_id,
            build_id,
            phase: Phase::Launch,
            next_master: 0,
            next_helper: 0,
            stage: Stage::Hello,
            source_len: 0,
            catalog_len: 0,
            input_received: [false; 2],
            master_transfer: None,
            helper_transfer: None,
            pending: BTreeSet::new(),
            last_call: None,
            request: None,
            last_request: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_closed(&self) -> bool {
        self.stage == Stage::Closed
    }

    /// Validates and records a sent or received frame. Sequence numbers start at zero per sender.
    ///
    /// # Errors
    /// Bad identity, phase, sequence, correlation, range or transition. Closes the conversation on error.
    /// # Panics
    /// Does not panic.
    pub fn accept(&mut self, sender: Endpoint, frame: &Envelope) -> Result<(), Error> {
        let result = self.accept_inner(sender, frame);
        if result.is_err() {
            self.stage = Stage::Closed;
            self.phase = Phase::End;
        }
        result
    }

    fn accept_inner(&mut self, sender: Endpoint, frame: &Envelope) -> Result<(), Error> {
        use Endpoint::{Helper, Master};
        use Message::*;

        crate::codec::validate(frame)?;
        let seq = match sender {
            Endpoint::Master => &mut self.next_master,
            Endpoint::Helper => &mut self.next_helper,
        };
        if self.stage == Stage::Closed
            || frame.script_id != self.script_id
            || frame.phase != self.phase
            || frame.sequence.0 != *seq
        {
            return Err(frame_err!(Protocol, "invalid frame identity or sequence"));
        }
        *seq = seq
            .checked_add(1)
            .ok_or_else(|| frame_err!(Protocol, "sequence exhausted"))?;
        if (self.master_transfer.is_some() || self.helper_transfer.is_some())
            && !matches!(
                frame.message,
                TransferStart { .. } | TransferChunk { .. } | TransferAck { .. } | Abort { .. }
            )
        {
            return Err(frame_err!(Protocol, "unfinished transfer"));
        }
        match (self.stage, sender, &frame.message) {
            (Stage::Hello, Master, Hello { protocol, build_id })
            | (Stage::HelloAck, Helper, HelloAck { protocol, build_id })
                if *protocol == PROTOCOL_VERSION && build_id == &self.build_id =>
            {
                self.stage = if self.stage == Stage::Hello {
                    Stage::HelloAck
                } else {
                    Stage::Run
                };
            }
            (
                Stage::Run,
                Master,
                Run {
                    source_bytes,
                    catalog_bytes,
                    ..
                },
            ) => {
                self.source_len = *source_bytes as usize;
                self.catalog_len = *catalog_bytes as usize;
                self.stage = Stage::Startup;
            }
            (Stage::Startup, Helper, StartupAck) if self.input_received == [true, true] => {
                self.stage = Stage::Check;
                self.phase = Phase::Check;
            }
            (Stage::Check, Helper, CheckDiagnostic { .. }) => {}
            (Stage::Check, Helper, ComputeReady) => self.stage = Stage::Ready,
            (Stage::Ready, Master, ComputeStart { lease_ms }) if *lease_ms > 0 => {
                self.stage = Stage::Running;
                self.phase = Phase::Compute;
            }
            (Stage::Resume, Master, Resume) => {
                self.stage = Stage::Running;
                self.phase = Phase::Compute;
            }
            (Stage::Running, Helper, Print { .. }) => {}
            (
                Stage::Running,
                Helper,
                Call {
                    call_id,
                    site,
                    range,
                    ..
                },
            ) => {
                range.validate(self.source_len)?;
                if let CallSite::Gathered { await_range, .. } = site
                    && !await_range.validate(self.source_len)?.contains(*range)
                {
                    return Err(frame_err!(InvalidRange, "call lies outside its gather"));
                }
                if self.last_call.is_some_and(|last| *call_id <= last) {
                    return Err(frame_err!(Protocol, "duplicate or unordered call id"));
                }
                self.last_call = Some(*call_id);
                self.pending.insert(*call_id);
            }
            (
                Stage::Running,
                Helper,
                Blocked {
                    call_ids,
                    await_range,
                },
            ) => {
                await_range.validate(self.source_len)?;
                if !call_ids.iter().copied().eq(self.pending.iter().copied()) {
                    return Err(frame_err!(Protocol, "unknown pending call id"));
                }
                self.suspend();
            }
            (Stage::Waiting, Master, Results { items }) if self.request.is_none() => {
                if items
                    .iter()
                    .any(|item| !self.pending.contains(&item.call_id))
                {
                    return Err(frame_err!(Protocol, "unexpected call result"));
                }
                for item in items {
                    self.pending.remove(&item.call_id);
                }
                self.stage = Stage::Resume;
            }
            (Stage::Running, Helper, State { request_id, .. }) => {
                self.ask(*request_id, Request::State(*request_id))?;
            }
            (
                Stage::Running,
                Helper,
                File {
                    request_id, range, ..
                },
            ) => {
                range.validate(self.source_len)?;
                self.ask(*request_id, Request::File(*request_id))?;
            }
            (Stage::Waiting, Master, StateResult { request_id, .. })
                if self.request == Some(Request::State(*request_id)) =>
            {
                self.request = None;
                self.stage = Stage::Resume;
            }
            (Stage::Waiting, Master, FileResult { request_id, .. })
                if self.request == Some(Request::File(*request_id)) =>
            {
                self.request = None;
                self.stage = Stage::Resume;
            }
            (Stage::Running, Helper, Terminal { .. })
            | (
                Stage::Startup | Stage::Check,
                Helper,
                Terminal {
                    status:
                        TerminalStatus::Error
                        | TerminalStatus::TimedOut
                        | TerminalStatus::Cancelled
                        | TerminalStatus::Interrupted,
                    ..
                },
            ) => {
                self.stage = Stage::TerminalAck;
                self.phase = Phase::End;
            }
            (Stage::TerminalAck, Master, TerminalAck) | (Stage::AbortAck, Helper, AbortAck) => {
                self.stage = Stage::Closed
            }
            (stage, Master, Abort { .. })
                if !matches!(stage, Stage::AbortAck | Stage::TerminalAck) =>
            {
                self.master_transfer = None;
                self.helper_transfer = None;
                self.stage = Stage::AbortAck;
                self.phase = Phase::End;
            }
            (
                Stage::Startup | Stage::Running | Stage::Waiting,
                _,
                TransferStart { .. } | TransferChunk { .. } | TransferAck { .. },
            ) => self.transfer(sender, &frame.message)?,
            _ => return Err(frame_err!(Protocol, "unexpected frame for phase")),
        }
        Ok(())
    }

    /// Accepts a transfer reference after chunks and acknowledgment.
    /// Caller supplies the logical message decoded from that exact transfer.
    ///
    /// # Errors
    /// Invalid transfer identity, kind or message. Closes the conversation on rejection.
    /// # Panics
    /// Does not panic.
    pub fn accept_transferred(
        &mut self,
        sender: Endpoint,
        frame: &Envelope,
        message: Message,
    ) -> Result<(), Error> {
        let result = self.accept_transferred_inner(sender, frame, message);
        if result.is_err() {
            self.phase = Phase::End;
            self.stage = Stage::Closed;
        }
        result
    }

    fn accept_transferred_inner(
        &mut self,
        sender: Endpoint,
        frame: &Envelope,
        message: Message,
    ) -> Result<(), Error> {
        let Message::Transferred { transfer_id, kind } = frame.message else {
            return Err(frame_err!(Protocol, "expected transfer reference"));
        };
        let transfer = self
            .transfer_slot(sender)
            .take()
            .ok_or_else(|| frame_err!(Protocol, "missing transfer"))?;
        if transfer.id != transfer_id || transfer.kind != kind || !transfer.acknowledged {
            return Err(frame_err!(Protocol, "invalid transfer reference"));
        }
        crate::codec::validate_kind(kind, &message)?;
        let decoded = Envelope {
            script_id: frame.script_id,
            sequence: frame.sequence,
            phase: frame.phase,
            message,
        };
        self.accept_inner(sender, &decoded)
    }

    fn transfer_slot(&mut self, sender: Endpoint) -> &mut Option<Transfer> {
        match sender {
            Endpoint::Master => &mut self.master_transfer,
            Endpoint::Helper => &mut self.helper_transfer,
        }
    }

    fn transfer(&mut self, sender: Endpoint, message: &Message) -> Result<(), Error> {
        use Endpoint::{Helper, Master};
        use TransferKind::{Args, Catalog, File, Output, Result, Source, State};
        match message {
            Message::TransferStart {
                transfer_id,
                kind,
                total_bytes,
            } => {
                let total = *total_bytes as usize;
                let allowed = match (self.stage, sender, kind) {
                    (Stage::Startup, Master, Source) => {
                        !matches!(self.input_received, [true, _]) && total == self.source_len
                    }
                    (Stage::Startup, Master, Catalog) => {
                        !matches!(self.input_received, [_, true]) && total == self.catalog_len
                    }
                    (Stage::Running, Helper, Args | Output | State | File | Result)
                    | (Stage::Waiting, Master, Result | State | File) => total <= MAX_TEXT_BYTES,
                    _ => false,
                };
                let slot = self.transfer_slot(sender);
                if !allowed || slot.is_some() {
                    return Err(frame_err!(Protocol, "unexpected transfer start"));
                }
                *slot = Some(Transfer {
                    id: *transfer_id,
                    kind: *kind,
                    total,
                    received: 0,
                    complete: false,
                    acknowledged: false,
                });
            }
            Message::TransferChunk {
                transfer_id,
                offset,
                bytes,
                final_chunk,
            } => {
                let transfer = self
                    .transfer_slot(sender)
                    .as_mut()
                    .ok_or_else(|| frame_err!(Protocol, "chunk without transfer"))?;
                let end = (*offset as usize)
                    .checked_add(bytes.len())
                    .ok_or_else(|| frame_err!(InvalidChunk, "chunk offset overflow"))?;
                if transfer.complete
                    || transfer.id != *transfer_id
                    || transfer.received != *offset as usize
                    || end > transfer.total
                    || *final_chunk != (end == transfer.total)
                    || (bytes.is_empty() && !*final_chunk)
                {
                    return Err(frame_err!(InvalidChunk, "invalid transfer chunk"));
                }
                transfer.received = end;
                transfer.complete = *final_chunk;
            }
            Message::TransferAck { transfer_id } => {
                let slot = self.transfer_slot(match sender {
                    Master => Helper,
                    Helper => Master,
                });
                let transfer = slot
                    .as_mut()
                    .ok_or_else(|| frame_err!(Protocol, "ack without transfer"))?;
                if transfer.id != *transfer_id || !transfer.complete || transfer.acknowledged {
                    return Err(frame_err!(Protocol, "invalid transfer acknowledgment"));
                }
                transfer.acknowledged = true;
                let input = match transfer.kind {
                    Source => Some(0),
                    Catalog => Some(1),
                    _ => None,
                };
                if let Some(input) = input {
                    *slot = None;
                    if let Some(received) = self.input_received.get_mut(input) {
                        *received = true;
                    }
                }
            }
            _ => return Err(frame_err!(Protocol, "expected transfer frame")),
        }
        Ok(())
    }

    fn ask(&mut self, id: u64, request: Request) -> Result<(), Error> {
        if self.last_request.is_some_and(|last| id <= last) {
            return Err(frame_err!(Protocol, "duplicate or unordered request"));
        }
        self.last_request = Some(id);
        self.request = Some(request);
        self.suspend();
        Ok(())
    }

    fn suspend(&mut self) {
        self.stage = Stage::Waiting;
        self.phase = Phase::Suspension;
    }
}
