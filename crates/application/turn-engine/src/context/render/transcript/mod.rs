//! A step as plain text, for a summary that reads the conversation in parts.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::CallIdPrefix;
use session::{
    BranchTurn,
    re_exports::{ArgsContent, BlockKind},
};

use super::{super::BlobTexts, carries_args, content_text, exact_args, result, truncated};

/// The reply of `round` without its reasoning, and its scripts with their results. Results are
/// cut as in a request and named by the id `recall` takes.
pub(in crate::context) fn reply_text(turn: &BranchTurn, round: u32, texts: &BlobTexts) -> String {
    let mut parts = Vec::new();
    let mut blocks: Vec<_> = turn
        .blocks
        .iter()
        .filter(|block| block.round == round && block.kind == BlockKind::Text)
        .collect();
    blocks.sort_by_key(|block| block.ordinal);
    let blocks = blocks.iter().filter_map(|block| block.content.as_ref());
    parts.extend(blocks.map(|content| format!("[Model]\n{}", content_text(content))));
    let mut calls: Vec<_> = turn
        .tool_calls
        .iter()
        .filter(|call| call.round == round && call.origin.parent().is_none())
        .collect();
    calls.sort_by_key(|call| call.origin.ordinal());
    for call in calls {
        let id = CallIdPrefix::short(call.tool_call_id);
        let script = match (exact_args(call, texts), &call.args) {
            _ if !carries_args(call) => "refused, it did not run".to_owned(),
            (Some(args), _) => args.to_owned(),
            (None, ArgsContent::Blob { blob, preview }) => truncated(preview.as_str(), blob.size),
            (None, ArgsContent::Inline(text)) => text.as_str().to_owned(),
        };
        let result = result::tool_result(call, texts);
        parts.push(format!("[Script {id}]\n{script}"));
        parts.push(format!("[Result of script {id}]\n{result}"));
    }
    parts.join("\n\n")
}
