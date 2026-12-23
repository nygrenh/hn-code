//! Renders one stored turn as provider messages.
use crate::prelude::*;

use std::collections::BTreeSet;

use agent::{
    ChatBlock, ChatMessage, ProviderCallId, ProviderCaps, ReasoningReplay, ReplayFormat,
    ReplayState, ToolArgs, ToolCallRequest, ToolName,
};
use session::{
    BlockRecord, BlockState, BranchTurn, MessageRecord, ToolCallRecord,
    re_exports::{ArgsContent, Content, ReplayBody, ReplayContent, ToolOrigin},
};

use super::BlobTexts;
use crate::convert::block_kind_from_record;

mod result;

/// A rendered turn, or why it has no usable rendering.
pub(super) enum Rendered {
    Messages(Vec<ChatMessage>),
    /// Larger than the room given; rendering stopped there.
    TooLarge,
    /// The provider needs replay state that no longer matches the sent tool calls.
    Unreplayable,
}

/// Per round: its user or steer messages, the assistant message, then the results.
/// Stops at the round that passes `room` bytes.
pub(super) fn render_turn(
    turn: &BranchTurn,
    caps: ProviderCaps,
    texts: &BlobTexts,
    room: u64,
) -> Result<Rendered, Error> {
    let rounds: BTreeSet<u32> = turn
        .messages
        .iter()
        .map(|message| message.before_round)
        .chain(turn.blocks.iter().map(|block| block.round))
        .chain(turn.tool_calls.iter().map(|call| call.round))
        .chain(turn.rounds.iter().map(|record| record.round))
        .collect();
    let mut messages = Vec::new();
    let mut used = 0_u64;
    let mut counted = 0;
    for round in rounds {
        let added = messages.get(counted..).map_or(0, super::rendered_bytes);
        used = used.saturating_add(added);
        counted = messages.len();
        if used > room {
            return Ok(Rendered::TooLarge);
        }
        let user = turn.messages.iter().filter(|m| m.before_round == round);
        messages.extend(user.filter_map(|message| user_message(message, texts)));
        let mut blocks: Vec<&BlockRecord> = turn
            .blocks
            .iter()
            .filter(|block| block.round == round)
            .collect();
        blocks.sort_by_key(|block| block.ordinal);
        let blocks: Vec<ChatBlock> = blocks
            .into_iter()
            .filter_map(|block| chat_block(block, caps))
            .collect();
        let mut calls: Vec<&ToolCallRecord> = turn
            .tool_calls
            .iter()
            .filter(|call| call.round == round && call.origin.parent().is_none())
            .collect();
        calls.sort_by_key(|call| call.origin.ordinal());
        let omitted = turn
            .rounds
            .iter()
            .find(|record| record.round == round)
            .and_then(|record| record.admission)
            .is_some_and(|admission| admission.cutoff.is_some());
        let sanitized = calls
            .iter()
            .any(|call| call.decision != session::ToolDecision::Delegated);
        if blocks.is_empty() && calls.is_empty() {
            if omitted {
                messages.push(ChatMessage::User {
                    text: "[Unadmitted tool calls were omitted and never ran.]".to_owned(),
                });
            }
            continue;
        }
        let requests = calls
            .iter()
            .map(|call| tool_call(call))
            .collect::<Result<Vec<_>, Error>>()?;
        let results: Vec<ChatMessage> = requests
            .iter()
            .zip(&calls)
            .map(|(request, call)| ChatMessage::ToolResult {
                call_id: request.id().clone(),
                content: result::tool_result(call, texts),
            })
            .collect();
        messages.push(ChatMessage::Assistant {
            blocks,
            tool_calls: requests,
            replay: if omitted || sanitized {
                if caps.reasoning_replay == ReasoningReplay::Required
                    && caps.replay_format.is_some()
                {
                    return Ok(Rendered::Unreplayable);
                }
                None
            } else {
                round_replay(turn, round, caps.replay_format, texts)?
            },
        });
        messages.extend(results);
        if omitted {
            messages.push(ChatMessage::User {
                text: "[Unadmitted suffix of the preceding tool calls was omitted and never ran.]"
                    .to_owned(),
            });
        }
    }
    let last = messages.get(counted..).map_or(0, super::rendered_bytes);
    if used.saturating_add(last) > room {
        return Ok(Rendered::TooLarge);
    }
    Ok(Rendered::Messages(messages))
}

/// The same measure `ChatRequest::input_bytes` uses.
pub(super) fn message_bytes(message: &ChatMessage) -> usize {
    match message {
        ChatMessage::User { text } => text.len(),
        ChatMessage::Assistant {
            blocks,
            tool_calls,
            replay,
        } => {
            let blocks: usize = blocks.iter().map(|block| block.text.len()).sum();
            let replay = replay.as_ref().map_or(0, |state| state.json().len());
            let calls: usize = tool_calls
                .iter()
                .map(|call| {
                    call.id().as_str().len()
                        + call.name().as_str().len()
                        + call.arguments().as_str().len()
                })
                .sum();
            blocks + calls + replay
        }
        ChatMessage::ToolResult { call_id, content } => call_id.as_str().len() + content.len(),
    }
}

// A blob without loaded text renders as its preview and a note.
fn content_text(content: &Content) -> String {
    match content {
        Content::Inline(text) => text.as_str().to_owned(),
        Content::Blob { blob, preview } => truncated(preview.as_str(), blob.size),
    }
}

fn truncated(prefix: &str, size: u64) -> String {
    format!("{prefix}\n[truncated: the full content is {size} bytes]")
}

/// A user message carries its loaded blob text, whole or as a noted prefix.
fn user_text(content: &Content, texts: &BlobTexts) -> String {
    match content {
        Content::Blob { blob, .. } => match texts.get(blob.digest) {
            Some((text, true)) => text.to_owned(),
            Some((text, false)) => truncated(text, blob.size),
            None => content_text(content),
        },
        Content::Inline(_) => content_text(content),
    }
}

fn user_message(message: &MessageRecord, texts: &BlobTexts) -> Option<ChatMessage> {
    let mut text = user_text(&message.content, texts);
    for attachment in &message.attachments {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "[attachment: {}, {} bytes]",
            attachment.name.as_str(),
            attachment.blob.size
        ));
    }
    (!text.is_empty()).then_some(ChatMessage::User { text })
}

fn chat_block(block: &BlockRecord, caps: ProviderCaps) -> Option<ChatBlock> {
    if block.state != BlockState::Completed {
        return None;
    }
    let kind = block_kind_from_record(block.kind)?;
    if kind == agent::BlockKind::Thinking && caps.reasoning_replay != ReasoningReplay::Required {
        return None;
    }
    let text = content_text(block.content.as_ref()?);
    (!text.is_empty()).then_some(ChatBlock { kind, text })
}

/// The round's replay state when its format is the provider's; a blob needs its
/// whole text loaded, else the state is left out.
fn round_replay(
    turn: &BranchTurn,
    round: u32,
    format: Option<ReplayFormat>,
    texts: &BlobTexts,
) -> Result<Option<ReplayState>, Error> {
    let Some(format) = format else {
        return Ok(None);
    };
    let Some(ReplayContent { body, .. }) = turn
        .rounds
        .iter()
        .find(|record| record.round == round)
        .and_then(|record| record.replay.as_ref())
        .filter(|replay| replay.format.as_str() == format.as_str())
    else {
        return Ok(None);
    };
    let json = match body {
        ReplayBody::Inline(text) => text.as_str(),
        ReplayBody::Blob(blob) => match texts.get(blob.digest) {
            Some((text, true)) => text,
            Some((_, false)) | None => return Ok(None),
        },
    };
    ReplayState::try_new(format, json)
        .map(Some)
        .map_err(|source| {
            turn_engine_err!(
                CorruptView { field: "replay" },
                "stored replay state is unusable",
                source
            )
        })
}

fn tool_call(call: &ToolCallRecord) -> Result<ToolCallRequest, Error> {
    let corrupt = |field| {
        move |source: agent::Error| {
            turn_engine_err!(
                CorruptView { field },
                "stored tool call is unusable",
                source
            )
        }
    };
    let ToolOrigin::Model {
        provider_call_id, ..
    } = &call.origin
    else {
        return Err(turn_engine_err!(
            CorruptView { field: "origin" },
            "child in model replay"
        ));
    };
    let args = match (&call.args, call.decision) {
        (ArgsContent::Inline(text), session::ToolDecision::Delegated) => text.as_str(),
        _ => r##"{"code":"# refused invocation omitted"}"##,
    };
    Ok(ToolCallRequest::new(
        ProviderCallId::try_new(provider_call_id.as_str()).map_err(corrupt("provider_call_id"))?,
        ToolName::try_new(agent::RUN_SCRIPT_NAME).map_err(corrupt("tool_name"))?,
        ToolArgs::try_new(args).map_err(corrupt("args"))?,
    ))
}
