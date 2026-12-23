//! A finished model call as `ModelCallCompleted`, with its replay state placed.
use crate::prelude::*;

use agent::ReplayState;
use session::{
    ModelCallCompleted,
    re_exports::{BoundedText, MediaType, REPLAY_MEDIA_TYPE, ReplayBody, ReplayContent, TurnId},
};
use turn_engine::TurnFact;

use crate::SessionBlobs;

use super::super::{SessionActor, millis};

impl SessionActor {
    /// `ModelCallCompleted` of a `RoundCompleted` fact; another fact is an internal error.
    pub(super) async fn round_completed(
        &self,
        turn: TurnId,
        fact: TurnFact,
    ) -> Result<ModelCallCompleted, Error> {
        let TurnFact::RoundCompleted {
            round,
            status,
            intent_count,
            finish_reason,
            error_class,
            usage,
            latency,
            first_event,
            served_model,
            served_provider,
            replay,
        } = fact
        else {
            return Err(session_runtime_err!(Internal, "not a round completion"));
        };
        let replay = match replay {
            Some(state) => Some(place_replay(&*self.ports.blobs, state).await?),
            None => None,
        };
        Ok(ModelCallCompleted {
            turn_id: turn,
            round,
            status,
            intent_count,
            finish_reason,
            error_class,
            usage,
            latency_ms: millis(latency),
            first_event_ms: first_event.map(millis),
            served_model: served_model.map(|model| BoundedText::truncated(model.as_str())),
            served_provider: served_provider.map(|name| BoundedText::truncated(name.as_str())),
            replay,
        })
    }
}

/// Inline JSON when it fits the event, else an `application/json` blob written first.
async fn place_replay(
    blobs: &dyn SessionBlobs,
    state: ReplayState,
) -> Result<ReplayContent, Error> {
    let format = BoundedText::truncated(state.format().as_str());
    let body = match BoundedText::new(state.json()) {
        Ok(inline) => ReplayBody::Inline(inline),
        Err(_too_long) => {
            let media_type = MediaType::new(REPLAY_MEDIA_TYPE).map_err(|source| {
                session_runtime_err!(Internal, "invalid replay media type", source)
            })?;
            ReplayBody::Blob(
                blobs
                    .put(media_type, state.into_json().into_bytes())
                    .await?,
            )
        }
    };
    Ok(ReplayContent { format, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex;

    use agent::ReplayFormat;
    use base::BoxFuture;
    use session::re_exports::{BlobDigest, BlobRef};

    /// Records each write's media type and size.
    #[derive(Default)]
    struct RecordingBlobs(Mutex<Vec<(String, usize)>>);

    impl SessionBlobs for RecordingBlobs {
        fn put(
            &self,
            media_type: MediaType,
            bytes: Vec<u8>,
        ) -> BoxFuture<'_, Result<BlobRef, Error>> {
            self.0
                .lock()
                .expect("lock")
                .push((media_type.as_str().to_owned(), bytes.len()));
            Box::pin(async move {
                Ok(BlobRef {
                    digest: BlobDigest::of(&bytes),
                    size: bytes.len() as u64,
                    media_type,
                })
            })
        }
    }

    fn state(bytes: usize) -> ReplayState {
        ReplayState::try_new(
            ReplayFormat::OpenRouterReasoningDetailsV1,
            "x".repeat(bytes),
        )
        .expect("valid state")
    }

    #[tokio::test]
    async fn replay_state_up_to_the_inline_bound_stays_inline_and_longer_is_a_json_blob() {
        let blobs = RecordingBlobs::default();
        let inline = place_replay(&blobs, state(16_384)).await.expect("placed");
        assert!(matches!(inline.body, ReplayBody::Inline(_)));
        assert_eq!(inline.format.as_str(), "openrouter.reasoning_details.v1");
        assert!(blobs.0.lock().expect("lock").is_empty());

        let blob = place_replay(&blobs, state(16_385)).await.expect("placed");
        assert!(matches!(blob.body, ReplayBody::Blob(ref blob) if blob.size == 16_385));
        assert_eq!(
            *blobs.0.lock().expect("lock"),
            [(REPLAY_MEDIA_TYPE.to_owned(), 16_385)]
        );
    }
}
