//! Streamed blocks: open, append within `max_block_bytes`, complete.
use crate::prelude::*;

use session::re_exports::BlockId;

use crate::{
    MAX_DELTA_BYTES, TurnDelta, TurnFact, chunk::text_pieces, convert::block_kind_to_record,
};

use super::super::{Halt, OpenBlock, Run};

impl Run<'_> {
    pub(super) async fn open_block(
        &mut self,
        round: u32,
        index: agent::BlockIndex,
        kind: agent::BlockKind,
    ) -> Result<(), Halt> {
        let block = BlockId::random().map_err(|source| {
            Halt::from_error(
                turn_engine_err!(Entropy, "no block id", source),
                &self.cancel,
            )
        })?;
        let ordinal = self.next_ordinal;
        self.commit(TurnFact::BlockStarted {
            block,
            round,
            ordinal,
            kind: block_kind_to_record(kind),
        })
        .await?;
        self.next_ordinal = ordinal.saturating_add(1);
        self.open = Some(OpenBlock {
            block,
            index,
            kind,
            text: String::new(),
        });
        Ok(())
    }

    // The block stays open until the ack, so a Stop mid-commit still reports its text.
    pub(super) async fn close_block(&mut self) -> Result<(), Halt> {
        let Some(open) = &self.open else {
            return Ok(());
        };
        let fact = TurnFact::BlockCompleted {
            block: open.block,
            text: open.text.clone(),
        };
        self.commit(fact).await?;
        self.open = None;
        Ok(())
    }

    /// Appends text; a block reaching `max_block_bytes` ends and a new one starts.
    pub(super) async fn append(
        &mut self,
        round: u32,
        index: agent::BlockIndex,
        kind: agent::BlockKind,
        text: &str,
    ) -> Result<(), Halt> {
        let max = self.spec.config.parts().max_block_bytes;
        let mut rest = text;
        while !rest.is_empty() {
            let open = self
                .open
                .as_mut()
                .filter(|open| open.index == index && open.kind == kind)
                .ok_or_else(|| Halt::invalid_response("provider delta names no open block"))?;
            let room = max.saturating_sub(open.text.len());
            let take = (0..=room.min(rest.len()))
                .rev()
                .find(|end| rest.is_char_boundary(*end))
                .unwrap_or_default();
            if take == 0 {
                self.close_block().await?;
                self.open_block(round, index, kind).await?;
                continue;
            }
            let (piece, tail) = rest.split_at(take);
            rest = tail;
            open.text.push_str(piece);
            let block = open.block;
            for text in text_pieces(piece, MAX_DELTA_BYTES) {
                let text = text.to_owned();
                self.ports.port.delta(TurnDelta::Block { block, text });
            }
        }
        Ok(())
    }
}
