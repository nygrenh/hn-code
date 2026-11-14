//! Resolving payload blobs and placing long block text (S3-1 §2.13).
use crate::prelude::*;

use std::collections::BTreeMap;

use session::{
    ContentPlacement, ResolvedMessage, place_text,
    re_exports::{BlobDigest, BlobRef, Content},
};

use crate::SessionBlobs;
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
    /// Blob-write errors are returned so the referencing commit cannot hide storage failure.
    pub(in crate::actor) async fn place_block(&self, text: String) -> Result<Content, Error> {
        place_block_with(&*self.ports.blobs, text).await
    }
}

async fn place_block_with(blobs: &dyn SessionBlobs, text: String) -> Result<Content, Error> {
    match place_text(&text) {
        ContentPlacement::Inline(content) => Ok(content),
        ContentPlacement::NeedsBlob { preview } => {
            let blob = blobs.put_text(text).await?;
            Ok(Content::Blob { blob, preview })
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

#[cfg(test)]
mod tests {
    use super::*;

    use base::BoxFuture;
    use session::re_exports::BlobRef;

    #[derive(Debug)]
    struct FailingBlobs;

    impl SessionBlobs for FailingBlobs {
        fn put(
            &self,
            _media_type: session::re_exports::MediaType,
            _bytes: Vec<u8>,
        ) -> BoxFuture<'_, Result<BlobRef, Error>> {
            Box::pin(async {
                Err(session_runtime_err!(
                    Blob,
                    "blob write failed",
                    std::io::Error::other("disk full")
                ))
            })
        }
    }

    #[tokio::test]
    async fn place_block_returns_blob_write_error_with_source() {
        let error = place_block_with(&FailingBlobs, "x".repeat(30 * 1024))
            .await
            .expect_err("blob write must fail");

        assert_eq!(error.kind(), ErrorKind::Blob);
        assert_eq!(error.to_string(), "blob write failed");
        assert_eq!(
            std::error::Error::source(&error).map(ToString::to_string),
            Some("disk full".to_owned())
        );
    }
}
