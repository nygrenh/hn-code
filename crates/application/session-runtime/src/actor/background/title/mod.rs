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
    BranchLimits, SessionDb,
    re_exports::{BlockKind, Content, ProfileId, TurnId},
};
use tokio::time::{Instant, timeout, timeout_at};
use work_queue::{FailureClass, ResourceRequest, Title};

use crate::{MasterResources, ModelResolver};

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
    pub(in crate::actor) default_profile: Option<ProfileId>,
    pub(in crate::actor) from_turn: TurnId,
    pub(in crate::actor) store_deadline: Duration,
    pub(in crate::actor) resource_wait: Duration,
    pub(in crate::actor) deadline: Duration,
}

impl TitleJob {
    /// Runs within `deadline`; cancellation ends it at once with a failure the actor
    /// replaces by `Stopped` for a Stop.
    pub(in crate::actor) async fn run(self, cancel: CancellationToken) -> TitleReport {
        let end = Instant::now() + self.deadline;
        tokio::select! {
            biased;
            () = cancel.cancelled() => TitleReport::Failed(FailureClass::Internal, "title job cancelled"),
            report = timeout_at(end, self.title(&cancel)) => report.unwrap_or(
                TitleReport::Failed(FailureClass::ProviderTimeout, "title generation timed out"),
            ),
        }
    }

    async fn title(&self, cancel: &CancellationToken) -> TitleReport {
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
        let model = ResourceRequest::model(resolved.choice.profile_id);
        let Ok(Ok(_permit)) = timeout(self.resource_wait, self.resources.acquire(model)).await
        else {
            return TitleReport::Failed(FailureClass::ResourceBusy, "the model stayed busy");
        };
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
        let limits = BranchLimits {
            max_turns: 1,
            max_bytes: u64::try_from(MAX_INPUT_BYTES).unwrap_or(u64::MAX),
            include_thinking: false,
            current: Some(self.from_turn),
        };
        let view = timeout(
            self.store_deadline,
            self.db.branch_view(self.from_turn, limits),
        )
        .await
        .ok()?
        .ok()?;
        let turn = view
            .turns
            .into_iter()
            .find(|turn| turn.turn.turn_id == self.from_turn)?;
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
