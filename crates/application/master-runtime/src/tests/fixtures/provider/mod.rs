//! A scripted fake provider and the factory that builds it.
use crate::prelude::*;

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use agent::{
    BlockIndex, BlockKind, ChatRequest, FinishReason, ModelEvent, ModelProvider, ProviderCaps,
    ReasoningReplay, TokenUsage,
    re_exports::{BoxStream, CancellationToken},
};
use catalog::{ModelProfile, ProviderKind};
use key_store::ProviderSecret;
use tokio::sync::Semaphore;

use crate::ModelProviderFactory;

/// One scripted step of a provider stream.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    Event(ModelEvent),
    /// Pauses the stream until the gate has a permit.
    Hold(Arc<Semaphore>),
    Hang,
}

pub(crate) fn text_round(body: &str) -> Vec<Step> {
    vec![
        Step::Event(ModelEvent::BlockStart {
            index: BlockIndex::new(0),
            kind: BlockKind::Text,
        }),
        Step::Event(ModelEvent::TextDelta {
            index: BlockIndex::new(0),
            text: body.to_owned(),
        }),
        Step::Event(ModelEvent::Usage(TokenUsage {
            input: 10,
            output: 5,
            ..TokenUsage::default()
        })),
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::EndTurn,
        }),
    ]
}

/// A [`text_round`] that keeps its block open after the text until `release` has a permit.
pub(crate) fn held_text_round(body: &str, release: &Arc<Semaphore>) -> Vec<Step> {
    let mut steps = text_round(body);
    // After the block start and its text.
    steps.insert(2, Step::Hold(Arc::clone(release)));
    steps
}

pub(crate) fn hanging_round() -> Vec<Step> {
    vec![
        Step::Event(ModelEvent::BlockStart {
            index: BlockIndex::new(0),
            kind: BlockKind::Text,
        }),
        Step::Hang,
    ]
}

/// Plays one script per call; the last script repeats.
#[derive(Debug)]
pub(crate) struct FakeProvider {
    scripts: Mutex<VecDeque<Vec<Step>>>,
    last: Mutex<Vec<Step>>,
}

impl ModelProvider for FakeProvider {
    fn stream<'a>(
        &'a self,
        _request: ChatRequest,
        _cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, agent::Error>> {
        let steps = match self.scripts.lock().expect("lock").pop_front() {
            Some(steps) => {
                self.last.lock().expect("lock").clone_from(&steps);
                steps
            }
            None => self.last.lock().expect("lock").clone(),
        };
        Box::pin(futures_util::stream::unfold(
            steps.into_iter(),
            |mut steps| async move {
                loop {
                    match steps.next()? {
                        Step::Event(event) => return Some((Ok(event), steps)),
                        Step::Hold(gate) => drop(gate.acquire().await.expect("gate")),
                        Step::Hang => std::future::pending().await,
                    }
                }
            },
        ))
    }

    fn capabilities(&self) -> ProviderCaps {
        ProviderCaps {
            tool_calls: true,
            thinking: true,
            reasoning_replay: ReasoningReplay::NotRequired,
            replay_format: None,
        }
    }
}

/// Builds the fake provider for kind `fake`; fails the first `fail` builds.
#[derive(Debug)]
pub(crate) struct FakeFactory {
    provider: Arc<FakeProvider>,
    pub(crate) fail: AtomicUsize,
    pub(crate) builds: AtomicUsize,
    pub(crate) secret_lengths: Mutex<Vec<usize>>,
}

impl FakeFactory {
    pub(crate) fn new(scripts: Vec<Vec<Step>>) -> Self {
        Self {
            provider: Arc::new(FakeProvider {
                scripts: Mutex::new(scripts.into()),
                last: Mutex::new(Vec::new()),
            }),
            fail: AtomicUsize::new(0),
            builds: AtomicUsize::new(0),
            secret_lengths: Mutex::new(Vec::new()),
        }
    }
}

impl ModelProviderFactory for FakeFactory {
    fn build(
        &self,
        profile: &ModelProfile,
        secret: Option<&ProviderSecret>,
    ) -> Result<Option<Arc<dyn ModelProvider>>, Error> {
        self.builds.fetch_add(1, Ordering::SeqCst);
        if let Some(secret) = secret {
            self.secret_lengths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(secret.expose().len());
        }
        let failing = self
            .fail
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if failing {
            return Err(master_runtime_err!(Provider, "fake provider build failed"));
        }
        if profile.parts().provider.kind() != ProviderKind::OpenAi {
            return Ok(None);
        }
        Ok(Some(Arc::clone(&self.provider) as Arc<dyn ModelProvider>))
    }
}
