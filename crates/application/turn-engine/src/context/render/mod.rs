//! Renders one stored turn as provider messages.
use crate::prelude::*;

use std::collections::BTreeSet;

use agent::{
    ChatBlock, ChatMessage, ProviderCallId, ProviderCaps, ReasoningReplay, ReplayFormat,
    ReplayState, ToolArgs, ToolCallRequest, ToolName,
};
use session::{
    BlockRecord, BlockState, BranchTurn, MessageRecord, ToolCallRecord,
    re_exports::{ArgsContent, Content, ReplayBody, ReplayContent, ToolStatus},
};

use super::BlobTexts;
use crate::convert::block_kind_from_record;

/// Per round: its user or steer messages, the assistant message, then the results.
pub(super) fn render_turn(
    turn: &BranchTurn,
    caps: ProviderCaps,
    texts: &BlobTexts,
) -> Result<Vec<ChatMessage>, Error> {
    let rounds: BTreeSet<u32> = turn
        .messages
        .iter()
        .map(|message| message.before_round)
        .chain(turn.blocks.iter().map(|block| block.round))
        .chain(turn.tool_calls.iter().map(|call| call.round))
        .collect();
    let mut messages = Vec::new();
    for round in rounds {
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
            .filter(|call| call.round == round)
            .collect();
        calls.sort_by_key(|call| call.ordinal);
        if blocks.is_empty() && calls.is_empty() {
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
                content: tool_result(call),
            })
            .collect();
        messages.push(ChatMessage::Assistant {
            blocks,
            tool_calls: requests,
            replay: round_replay(turn, round, caps.replay_format, texts)?,
        });
        messages.extend(results);
    }
    Ok(messages)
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
    let args = match &call.args {
        ArgsContent::Inline(text) => text.as_str(),
        ArgsContent::Blob { preview, .. } => preview.as_str(),
    };
    Ok(ToolCallRequest::new(
        ProviderCallId::try_new(call.provider_call_id.as_str())
            .map_err(corrupt("provider_call_id"))?,
        ToolName::try_new(call.tool_name.as_str()).map_err(corrupt("tool_name"))?,
        ToolArgs::try_new(args).map_err(corrupt("args"))?,
    ))
}

// Every call gets a result; one without a recorded end gets a synthesized one.
fn tool_result(call: &ToolCallRecord) -> String {
    let lead = match call.status {
        Some(ToolStatus::Ok) => None,
        None | Some(ToolStatus::Interrupted) => Some("tool call was interrupted and has no result"),
        Some(ToolStatus::Cancelled) => Some("tool call was cancelled"),
        Some(ToolStatus::Error) => Some("tool call failed"),
        Some(ToolStatus::TimedOut) => Some("tool call timed out"),
        Some(ToolStatus::NotPermitted) => Some("tool call is not permitted"),
        Some(ToolStatus::Denied) => Some("tool call was denied"),
        Some(ToolStatus::ApprovalTimedOut) => Some("tool call approval timed out"),
        Some(ToolStatus::WorkspaceBusy) => Some("tool call failed: the workspace stayed busy"),
        Some(ToolStatus::ResourceBusy) => Some("tool call failed: a resource stayed busy"),
        Some(ToolStatus::Unknown(_)) => Some("tool call ended with an unknown status"),
    };
    let mut parts: Vec<&str> = lead.into_iter().collect();
    parts.extend(
        call.summary
            .iter()
            .chain(&call.output_preview)
            .map(|text| text.as_str())
            .filter(|text| !text.is_empty()),
    );
    if call.output_truncated || call.output.is_some() {
        parts.push("[truncated: the full output is stored separately]");
    }
    parts.join("\n")
}
