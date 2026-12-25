//! One title job, in its child task: read the turn, ask the model, cut the answer.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{ChatMessage, ChatRequest, ChatRequestParts, ModelCallRef, ModelEvent};
use futures_util::StreamExt;
use runtime_base::CancellationToken;
use session::{
    SessionDb,
    re_exports::{BlockKind, Content, ProfileId, SessionId, TurnId},
};
use tokio::time::timeout;
use work_queue::{FailureClass, Title};

use crate::{
    MasterResources, ModelPurpose, ModelRequest, ModelResolver, ResolvedModel, WorkOrigin,
    active_slot::{ActiveGuard, ActiveSlot},
    work_slots::WorkSlots,
};

use super::MAX_TITLE_BYTES;

/// The instruction sent with the turn's text.
const TITLE_PROMPT: &str = "Write a short title (at most eight words) for the conversation \
below. Answer with the title only, without quotes or punctuation at the end.";

/// The turn text sent to the model, at most this many bytes.
const MAX_INPUT_BYTES: usize = 8 * 1024;

/// The model's answer is read up to this many bytes.
const MAX_ANSWER_BYTES: usize = 4 * 1024;

/// How a title job ended.
#[derive(Debug)]
pub(in crate::actor) enum TitleReport {
    /// A usable title.
    Title(Title),
    /// The job failed; the item fails with this class.
    Failed(FailureClass, &'static str),
}

/// What the job runs with; moved into its task.
pub(in crate::actor) struct TitleJob {
    pub(in crate::actor) db: Arc<dyn SessionDb>,
    pub(in crate::actor) models: Arc<dyn ModelResolver>,
    pub(in crate::actor) resources: Arc<dyn MasterResources>,
    pub(in crate::actor) active: ActiveSlot,
    pub(in crate::actor) session: SessionId,
    pub(in crate::actor) default_profile: Option<ProfileId>,
    pub(in crate::actor) from_turn: TurnId,
    pub(in crate::actor) store_deadline: Duration,
    /// From the slot at the model server to the title.
    pub(in crate::actor) deadline: Duration,
}

impl TitleJob {
    /// Waits for the model as long as the queue is, then asks it within `deadline`. Cancellation
    /// ends the job at once with a failure the actor replaces by `Stopped` for a Stop.
    pub(in crate::actor) async fn run(
        self,
        share: ActiveGuard,
        cancel: CancellationToken,
    ) -> TitleReport {
        tokio::select! {
            biased;
            () = cancel.cancelled() => TitleReport::Failed(FailureClass::Internal, "title job cancelled"),
            report = self.title(share, &cancel) => report,
        }
    }

    async fn title(&self, share: ActiveGuard, cancel: &CancellationToken) -> TitleReport {
        let Some(text) = self.turn_text().await else {
            return TitleReport::Failed(FailureClass::Internal, "the turn to title is unreadable");
        };
        let resolved = match timeout(
            self.store_deadline,
            self.models.resolve_title(self.default_profile),
        )
        .await
        {
            Ok(Ok(Some(resolved))) => resolved,
            Ok(Ok(None)) => {
                return TitleReport::Failed(FailureClass::NoProfile, "no title profile");
            }
            Ok(Err(_)) | Err(_) => {
                return TitleReport::Failed(
                    FailureClass::ProviderUnavailable,
                    "the title profile did not resolve",
                );
            }
        };
        let server = resolved.server.clone();
        let request = ModelRequest::of_session(server, self.session, ModelPurpose::Title);
        let place = self.resources.model_place(request);
        let slots = WorkSlots::new(self.active.clone(), WorkOrigin::Nobody, share, place);
        let Ok(()) = slots.next_request(&|_phase| {}).await else {
            return TitleReport::Failed(
                FailureClass::ResourceBusy,
                "the master takes no model requests",
            );
        };
        slots.request_sent();
        timeout(self.deadline, self.ask(&resolved, text, cancel))
            .await
            .unwrap_or(TitleReport::Failed(
                FailureClass::ProviderTimeout,
                "title generation timed out",
            ))
    }

    async fn ask(
        &self,
        resolved: &ResolvedModel,
        text: String,
        cancel: &CancellationToken,
    ) -> TitleReport {
        let request = ChatRequest::try_new(ChatRequestParts {
            call: ModelCallRef::new(self.from_turn, 1),
            system: Some(TITLE_PROMPT.to_owned()),
            messages: vec![ChatMessage::User { text }],
            tools: Vec::new(),
        });
        let Ok(request) = request else {
            return TitleReport::Failed(FailureClass::Internal, "the title request is invalid");
        };
        let mut stream = resolved.provider.stream(request, cancel.child());
        let mut answer = String::new();
        while let Some(event) = stream.next().await {
            match event {
                Ok(ModelEvent::TextDelta { text, .. }) => {
                    answer.push_str(&text);
                    if answer.len() >= MAX_ANSWER_BYTES {
                        break;
                    }
                }
                Ok(ModelEvent::Finish { .. }) => break,
                Ok(_) => {}
                Err(error) => {
                    return TitleReport::Failed(provider_class(error.kind()), "title call failed");
                }
            }
        }
        match clean(&answer).and_then(|title| Title::new(title).ok()) {
            Some(title) => TitleReport::Title(title),
            None => TitleReport::Failed(
                FailureClass::ProviderInvalidResponse,
                "the model gave no title",
            ),
        }
    }

    /// The turn's user message and its text blocks, as inline text or previews.
    async fn turn_text(&self) -> Option<String> {
        let turn = timeout(self.store_deadline, self.db.read_turn(self.from_turn))
            .await
            .ok()?
            .ok()?;
        let mut text = String::new();
        for message in &turn.messages {
            push_bounded(&mut text, content_text(&message.content));
        }
        for block in turn
            .blocks
            .iter()
            .filter(|block| block.kind == BlockKind::Text)
        {
            if let Some(content) = &block.content {
                push_bounded(&mut text, content_text(content));
            }
        }
        (!text.trim().is_empty()).then_some(text)
    }
}

fn content_text(content: &Content) -> &str {
    match content {
        Content::Inline(text) => text.as_str(),
        Content::Blob { preview, .. } => preview.as_str(),
    }
}

fn push_bounded(text: &mut String, part: &str) {
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    for character in part.chars() {
        if text.len() + character.len_utf8() > MAX_INPUT_BYTES {
            return;
        }
        text.push(character);
    }
}

/// The first non-empty line without surrounding quotes, cut to the title bound.
pub(in crate::actor) fn clean(answer: &str) -> Option<String> {
    let line = answer
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let line = line
        .trim_matches(|character: char| matches!(character, '"' | '\'' | '`' | '*' | '#'))
        .trim();
    let mut title = String::new();
    for character in line.chars() {
        if title.len() + character.len_utf8() > MAX_TITLE_BYTES {
            break;
        }
        title.push(character);
    }
    let title = title.trim_end().to_owned();
    (!title.is_empty()).then_some(title)
}

fn provider_class(kind: agent::ErrorKind) -> FailureClass {
    match kind {
        agent::ErrorKind::Authentication => FailureClass::ProviderAuth,
        agent::ErrorKind::Billing => FailureClass::ProviderBilling,
        agent::ErrorKind::RateLimited { .. } => FailureClass::ProviderRateLimited,
        agent::ErrorKind::Timeout => FailureClass::ProviderTimeout,
        agent::ErrorKind::InvalidResponse => FailureClass::ProviderInvalidResponse,
        agent::ErrorKind::InvalidRequest => FailureClass::ProviderInvalidRequest,
        agent::ErrorKind::ModelUnavailable => FailureClass::ProviderModelUnavailable,
        agent::ErrorKind::ContextTooLarge => FailureClass::ContextTooLarge,
        _ => FailureClass::ProviderUnavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_takes_the_first_line_without_quotes() {
        assert_eq!(
            clean("\n  \"Fix the flaky test\"  \nmore").as_deref(),
            Some("Fix the flaky test")
        );
    }

    #[test]
    fn clean_rejects_an_empty_answer_and_cuts_long_ones_at_a_character_boundary() {
        assert_eq!(clean("  \n\"\"\n"), None);
        let long = "é".repeat(300);
        let title = clean(&long).expect("title");
        assert!(title.len() <= MAX_TITLE_BYTES);
        assert!(title.chars().all(|character| character == 'é'));
    }
}
