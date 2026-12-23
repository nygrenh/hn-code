//! Loads the text of blob user messages and replay states for the context, bounded by
//! the budget.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{
    BranchTurn, BranchView,
    re_exports::{BlobDigest, BlobRef, Content, ReplayBody},
};

use agent::{MAX_CHAT_REQUEST_BYTES, MAX_REPLAY_STATE_BYTES, MAX_TOOL_PREVIEW_BYTES, ReplayFormat};

use super::{Halt, Run};
use crate::{BlobTexts, context::decode_prefix};

/// A blob text read earlier in this turn: the longest prefix read, and whether it is all.
pub(super) struct Cached {
    text: String,
    complete: bool,
}

impl Run<'_> {
    /// Texts of the view's blobs, newest turn first, within `allowance` bytes in all and
    /// half the request bound. Per turn, replay states of `replay` format come first and
    /// load whole or not at all; a message past the bound keeps its preview.
    pub(super) async fn blob_texts(
        &mut self,
        view: &BranchView,
        allowance: u64,
        replay: Option<ReplayFormat>,
    ) -> Result<BlobTexts, Halt> {
        let mut texts = BlobTexts::new();
        let mut left = usize::try_from(allowance)
            .unwrap_or(usize::MAX)
            .min(MAX_CHAT_REQUEST_BYTES / 2);
        let blobs = view
            .turns
            .iter()
            .rev()
            .flat_map(|turn| turn_blobs(turn, replay));
        for (blob, whole, cap) in blobs {
            if left == 0 {
                break;
            }
            if texts.get(blob.digest).is_some() {
                continue;
            }
            let size = usize::try_from(blob.size).unwrap_or(usize::MAX);
            if whole && (size > left || size > MAX_REPLAY_STATE_BYTES) {
                continue;
            }
            let want = size.min(left).min(cap);
            let Some((text, complete)) = self.load(&blob, want).await? else {
                continue;
            };
            if text.is_empty() || (whole && !complete) {
                continue;
            }
            left = left.saturating_sub(text.len());
            texts.insert(blob.digest, text, complete);
        }
        Ok(texts)
    }

    /// Up to `want` bytes of `blob`, from the cache when it holds enough.
    async fn load(&mut self, blob: &BlobRef, want: usize) -> Result<Option<(String, bool)>, Halt> {
        if let Some(cached) = self.blob_cache.get(&blob.digest)
            && (cached.complete || cached.text.len() >= want)
        {
            let text = prefix(&cached.text, want);
            let complete = cached.complete && text.len() == cached.text.len();
            return Ok(Some((text.to_owned(), complete)));
        }
        let read = self
            .guard(self.ports.port.read_blob(blob.clone(), want))
            .await?;
        let Some(bytes) = read else {
            return Ok(None);
        };
        let (text, complete) = decode_prefix(bytes, want, blob.size);
        self.remember(blob.digest, &text, complete);
        Ok(Some((text, complete)))
    }

    fn remember(&mut self, digest: BlobDigest, text: &str, complete: bool) {
        self.blob_cache.insert(
            digest,
            Cached {
                text: text.to_owned(),
                complete,
            },
        );
    }
}

/// A turn's blobs to load, newest first, each with whether it must load whole.
fn turn_blobs(
    turn: &BranchTurn,
    replay: Option<ReplayFormat>,
) -> impl Iterator<Item = (BlobRef, bool, usize)> + '_ {
    let replays = turn.rounds.iter().rev().filter_map(move |round| {
        let state = round.replay.as_ref()?;
        let wanted = replay.is_some_and(|format| format.as_str() == state.format.as_str());
        match &state.body {
            ReplayBody::Blob(blob) if wanted => Some((blob.clone(), true, MAX_REPLAY_STATE_BYTES)),
            ReplayBody::Blob(_) | ReplayBody::Inline(_) => None,
        }
    });
    let messages = turn
        .messages
        .iter()
        .rev()
        .filter_map(|message| match &message.content {
            Content::Blob { blob, .. } => Some((blob.clone(), false, usize::MAX)),
            Content::Inline(_) => None,
        });
    let script_outputs = turn
        .tool_calls
        .iter()
        .rev()
        .filter(|call| call.origin.parent().is_none() && call.output_preview.is_none())
        .filter_map(|call| {
            let output = call.output.as_ref()?;
            Some((output.clone(), false, MAX_TOOL_PREVIEW_BYTES))
        });
    replays.chain(messages).chain(script_outputs)
}

/// The longest prefix of `text` within `max` bytes, cut at a character boundary.
fn prefix(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default()
}
