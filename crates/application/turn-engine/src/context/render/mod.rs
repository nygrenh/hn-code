//! Renders one stored turn as provider messages.
use crate::prelude::*;

use std::collections::BTreeSet;

use agent::{
    ChatBlock, ChatMessage, ProviderCallId, ProviderCaps, ReasoningReplay, ReplayFormat,
    ReplayState, ToolArgs, ToolCallRequest, ToolName,
};
use session::{
    BlockRecord, BlockState, BranchTurn, MessageRecord, ToolCallRecord,
    re_exports::{ArgsContent, Content, FinishReason, ReplayBody, ReplayContent, ToolOrigin},
};

use super::BlobTexts;
use crate::convert::block_kind_from_record;

mod plain;
mod result;

/// Most bytes of one user message the context carries; the rest is cut with a note.
pub(crate) const MAX_USER_TEXT_BYTES: usize = 1024 * 1024;

/// Stands in for a refused script; its result names the reason.
const REFUSED_ARGS: &str = r##"{"code":"# refused invocation omitted"}"##;
/// Stands in for a script that ran and whose stored text is gone.
const UNREADABLE_ARGS: &str =
    r##"{"code":"# this script ran, but its stored text could not be read"}"##;

/// A rendered turn, or that it is too large.
pub(super) enum Rendered {
    Messages(Vec<ChatMessage>),
    /// Larger than the room given; rendering stopped there.
    TooLarge,
}

/// Whether the tool calls of `round` can go back exactly as the model made them.
pub(crate) fn is_exact(turn: &BranchTurn, round: u32) -> bool {
    let refused = |call: &&ToolCallRecord| {
        call.round == round
            && call.origin.parent().is_none()
            && call.decision != session::ToolDecision::Delegated
    };
    !omits_calls(turn, round) && !turn.tool_calls.iter().any(|call| refused(&call))
}

/// The arguments of a call as the model made them; `None` when their blob is not loaded whole.
fn exact_args<'a>(call: &'a ToolCallRecord, texts: &'a BlobTexts) -> Option<&'a str> {
    match &call.args {
        ArgsContent::Inline(text) => Some(text.as_str()),
        ArgsContent::Blob { blob, .. } => match texts.get(blob.digest) {
            Some((text, true)) => Some(text),
            Some((_, false)) | None => None,
        },
    }
}

/// Whether the model sees the arguments of `call` again. Those of a refused call are left out,
/// because its result says what was wrong.
pub(crate) fn carries_args(call: &ToolCallRecord) -> bool {
    call.origin.parent().is_none() && call.decision == session::ToolDecision::Delegated
}

/// Whether the arguments of every call that ran in `round` are at hand.
pub(crate) fn has_args(turn: &BranchTurn, round: u32, texts: &BlobTexts) -> bool {
    turn.tool_calls
        .iter()
        .filter(|call| call.round == round && carries_args(call))
        .all(|call| exact_args(call, texts).is_some())
}

/// Whether calls the model made in `round` were never admitted.
fn omits_calls(turn: &BranchTurn, round: u32) -> bool {
    turn.rounds
        .iter()
        .find(|record| record.round == round)
        .and_then(|record| record.admission)
        .is_some_and(|admission| admission.cutoff.is_some())
}

/// Per round: its user or steer messages, the assistant message, then the results.
/// A round that owes the provider a replay it cannot give exactly becomes plain text.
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
        let omitted = omits_calls(turn, round);
        if blocks.is_empty() && calls.is_empty() {
            if omitted {
                messages.push(omitted_calls(false));
            }
            continue;
        }
        let exact = is_exact(turn, round) && has_args(turn, round, texts);
        let replay = if exact {
            round_replay(turn, round, caps.replay_format, texts)?
        } else {
            None
        };
        if replay.is_none() && owes_replay(turn, round, caps) {
            messages.extend(plain::step(blocks, &calls, texts));
            if omitted {
                messages.push(omitted_calls(!calls.is_empty()));
            }
            continue;
        }
        let requests = calls
            .iter()
            .map(|call| tool_call(call, texts))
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
            replay,
        });
        messages.extend(results);
        if omitted {
            messages.push(omitted_calls(true));
        }
    }
    let last = messages.get(counted..).map_or(0, super::rendered_bytes);
    if used.saturating_add(last) > room {
        return Ok(Rendered::TooLarge);
    }
    Ok(Rendered::Messages(messages))
}

/// Says that calls were left out: the later ones of the step, or all of them.
fn omitted_calls(later: bool) -> ChatMessage {
    let text = if later {
        "[Unadmitted suffix of the preceding tool calls was omitted and never ran.]"
    } else {
        "[Unadmitted tool calls were omitted and never ran.]"
    };
    ChatMessage::User {
        text: text.to_owned(),
    }
}

/// Tells the turn after `turn` that its last reply is not whole; `None` when it is.
pub(super) fn cut_note(turn: &BranchTurn) -> Option<String> {
    let last = turn.rounds.iter().max_by_key(|record| record.round)?;
    let why = match last.finish_reason? {
        FinishReason::MaxTokens => "it reached its output limit",
        FinishReason::ContentFilter => "the provider's content filter stopped it",
        _ => return None,
    };
    Some(format!(
        "[Note from the system: your previous reply was cut off, because {why}.]"
    ))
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

/// A user message carries its loaded blob text up to [`MAX_USER_TEXT_BYTES`].
fn user_text(content: &Content, texts: &BlobTexts) -> String {
    match content {
        Content::Blob { blob, .. } => match texts.get(blob.digest) {
            Some((text, complete)) => {
                let end = text.floor_char_boundary(text.len().min(MAX_USER_TEXT_BYTES));
                if complete && end == text.len() {
                    text.to_owned()
                } else {
                    truncated(text.get(..end).unwrap_or_default(), blob.size)
                }
            }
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

/// The round's stored replay state, when its format is the provider's.
fn stored_replay(
    turn: &BranchTurn,
    round: u32,
    format: Option<ReplayFormat>,
) -> Option<&ReplayContent> {
    turn.rounds
        .iter()
        .find(|record| record.round == round)
        .and_then(|record| record.replay.as_ref())
        .filter(|replay| format.is_some_and(|format| replay.format.as_str() == format.as_str()))
}

/// Whether the provider expects replay state with this round: it sent some, or always does.
fn owes_replay(turn: &BranchTurn, round: u32, caps: ProviderCaps) -> bool {
    let always = caps.reasoning_replay == ReasoningReplay::Required && caps.replay_format.is_some();
    always || stored_replay(turn, round, caps.replay_format).is_some()
}

/// The round's replay state when its format is the provider's; `None` without it or
/// without the whole text of its blob.
fn round_replay(
    turn: &BranchTurn,
    round: u32,
    format: Option<ReplayFormat>,
    texts: &BlobTexts,
) -> Result<Option<ReplayState>, Error> {
    let Some(format) = format else {
        return Ok(None);
    };
    let Some(ReplayContent { body, .. }) = stored_replay(turn, round, Some(format)) else {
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

fn tool_call(call: &ToolCallRecord, texts: &BlobTexts) -> Result<ToolCallRequest, Error> {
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
    let args = if carries_args(call) {
        exact_args(call, texts).unwrap_or(UNREADABLE_ARGS)
    } else {
        REFUSED_ARGS
    };
    Ok(ToolCallRequest::new(
        ProviderCallId::try_new(provider_call_id.as_str()).map_err(corrupt("provider_call_id"))?,
        ToolName::try_new(agent::RUN_SCRIPT_NAME).map_err(corrupt("tool_name"))?,
        ToolArgs::try_new(args).map_err(corrupt("args"))?,
    ))
}
