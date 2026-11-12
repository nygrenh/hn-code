//! Resolving payload blobs and placing long block text (S3-1 §2.13).
use crate::prelude::*;

use std::collections::BTreeMap;

use session::{
    ContentPlacement, ResolvedMessage, place_text,
    re_exports::{BlobDigest, BlobRef, Content},
};
use work_queue::{MessageContent, TurnMessage};

use super::SessionActor;

impl SessionActor {
    /// Resolves a queued message's blobs from the `blobs` table; `None` when one is gone.
    pub(in crate::actor) async fn resolve_payload(
        &self,
        message: &TurnMessage,
    ) -> Result<Option<ResolvedMessage>, Error> {
        let blobs = self.lookup_blobs(&message_digests(message)).await?;
        Ok(ResolvedMessage::resolve(message, &|digest| blobs.get(digest).cloned()).ok())
    }

    /// Reads the `blobs` rows of `digests`; unregistered ones are absent from the map.
    pub(in crate::actor) async fn lookup_blobs(
        &self,
        digests: &[BlobDigest],
    ) -> Result<BTreeMap<BlobDigest, BlobRef>, Error> {
        let mut found = BTreeMap::new();
        for digest in digests {
            if let Some(blob) = self.read(self.db.blob(*digest), "blob read failed").await? {
                found.insert(*digest, blob);
            }
        }
        Ok(found)
    }

    /// Inline when it fits an event, else a blob written before the referencing commit.
    /// `None` when the blob could not be written; the block is then aborted.
    pub(in crate::actor) async fn place_block(&self, text: String) -> Option<Content> {
        match place_text(&text) {
            ContentPlacement::Inline(content) => Some(content),
            ContentPlacement::NeedsBlob { preview } => {
                let blob = self.ports.blobs.put_text(text).await.ok()?;
                Some(Content::Blob { blob, preview })
            }
        }
    }
}

/// The blobs a message names.
pub(in crate::actor) fn message_digests(message: &TurnMessage) -> Vec<BlobDigest> {
    let mut digests = Vec::new();
    if let MessageContent::Blob { digest, .. } = message.content() {
        digests.push(*digest);
    }
    digests.extend(
        message
            .attachments()
            .iter()
            .map(|attachment| attachment.digest),
    );
    digests
}
