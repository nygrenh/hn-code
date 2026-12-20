use crate::prelude::*;

use std::time::Instant;

#[derive(Debug, Default)]
pub struct TransferReceiver {
    active: Option<IncomingTransfer>,
}

#[derive(Debug)]
struct IncomingTransfer {
    id: u64,
    kind: TransferKind,
    expected: usize,
    bytes: Vec<u8>,
    deadline: Instant,
}

impl TransferReceiver {
    /// Reserves one transfer under the caller's remaining aggregate and kind-specific budget.
    ///
    /// # Errors
    /// Invalid size, overlap, or expired deadline. No allocation occurs on rejection.
    /// # Panics
    /// Does not panic.
    pub fn begin(
        &mut self,
        id: u64,
        kind: TransferKind,
        total: usize,
        limit: usize,
        deadline: Instant,
    ) -> Result<(), Error> {
        if self.active.is_some()
            || total > limit
            || total > MAX_TEXT_BYTES
            || (kind == TransferKind::Source && total > MAX_SOURCE_BYTES)
        {
            return Err(frame_err!(TooLarge, "invalid transfer reservation"));
        }
        if Instant::now() >= deadline {
            return Err(frame_err!(Deadline, "transfer deadline expired"));
        }
        self.active = Some(IncomingTransfer {
            id,
            kind,
            expected: total,
            bytes: Vec::with_capacity(total),
            deadline,
        });
        Ok(())
    }

    /// Appends a chunk, yielding the complete payload on the final chunk.
    ///
    /// # Errors
    /// Wrong ID, length, offset, final marker or expired deadline. Discards rejected transfer.
    /// # Panics
    /// Does not panic.
    pub fn push(
        &mut self,
        id: u64,
        offset: usize,
        bytes: &[u8],
        final_chunk: bool,
    ) -> Result<Option<(TransferKind, Vec<u8>)>, Error> {
        let mut transfer = self
            .active
            .take()
            .ok_or_else(|| frame_err!(InvalidChunk, "no active transfer"))?;
        if Instant::now() >= transfer.deadline {
            return Err(frame_err!(Deadline, "transfer deadline expired"));
        }
        let end = offset
            .checked_add(bytes.len())
            .ok_or_else(|| frame_err!(InvalidChunk, "chunk offset overflow"))?;
        if transfer.id != id
            || offset != transfer.bytes.len()
            || bytes.len() > MAX_CHUNK_BYTES
            || end > transfer.expected
            || final_chunk != (end == transfer.expected)
            || (bytes.is_empty() && !final_chunk)
        {
            return Err(frame_err!(InvalidChunk, "invalid chunk"));
        }
        transfer.bytes.extend_from_slice(bytes);
        if final_chunk {
            return Ok(Some((transfer.kind, transfer.bytes)));
        }
        self.active = Some(transfer);
        Ok(None)
    }

    pub fn reserved_bytes(&self) -> usize {
        self.active.as_ref().map_or(0, |transfer| transfer.expected)
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }
}
