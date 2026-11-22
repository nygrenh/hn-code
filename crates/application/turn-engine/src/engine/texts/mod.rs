//! Loads the text of blob user messages for the context, bounded by the budget.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{
    BranchView,
    re_exports::{BlobDigest, Content},
};

use agent::MAX_CHAT_REQUEST_BYTES;

use super::{Halt, Run};
use crate::{BlobTexts, context::decode_prefix};

/// A blob text read earlier in this turn: the longest prefix read, and whether it is all.
pub(super) struct Cached {
    text: String,
    complete: bool,
}

impl Run<'_> {
    /// Texts of the view's blob user messages, newest first, within `allowance` bytes in
    /// all and half the request bound; a message past that keeps its preview.
    pub(super) async fn blob_texts(
        &mut self,
        view: &BranchView,
        allowance: u64,
    ) -> Result<BlobTexts, Halt> {
        let mut texts = BlobTexts::new();
        let mut left = usize::try_from(allowance)
            .unwrap_or(usize::MAX)
            .min(MAX_CHAT_REQUEST_BYTES / 2);
        let blobs = view
            .turns
            .iter()
            .rev()
            .flat_map(|turn| turn.messages.iter().rev())
            .filter_map(|message| match &message.content {
                Content::Blob { blob, .. } => Some(blob.clone()),
                Content::Inline(_) => None,
            });
        for blob in blobs {
            if left == 0 {
                break;
            }
            if texts.get(blob.digest).is_some() {
                continue;
            }
            let want = usize::try_from(blob.size).unwrap_or(usize::MAX).min(left);
            let Some((text, complete)) = self.load(&blob, want).await? else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            left = left.saturating_sub(text.len());
            texts.insert(blob.digest, text, complete);
        }
        Ok(texts)
    }

    /// Up to `want` bytes of `blob`, from the cache when it holds enough.
    async fn load(
        &mut self,
        blob: &session::re_exports::BlobRef,
        want: usize,
    ) -> Result<Option<(String, bool)>, Halt> {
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

/// The longest prefix of `text` within `max` bytes, cut at a character boundary.
fn prefix(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default()
}
