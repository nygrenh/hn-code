//! Tool facts as events: arguments, approvals, outputs and diffs (S3-1 §2.13).
use crate::prelude::*;

use std::{fmt::Write as _, time::Duration};

use agent::{FileChange, LineOp, StructuredDiff, ToolArgs, ToolName, ToolOutcome};
use session::{
    ApprovalRequested, ContentPlacement, ToolCallCompleted, place_args,
    re_exports::{
        ApprovalId, ArgsContent, BlobRef, BoundedText, BoundedVec, DiffFile, DiffSummary,
        EffectSet, Effects, MediaType, ToolCallId, ToolStatus, TurnId,
    },
};
use tokio::time::Instant;

use crate::{SessionBlobs, ports::TEXT_MEDIA_TYPE};

use super::super::{SessionActor, millis};

/// Diff files listed inline; the blob holds all of them.
const MAX_DIFF_FILES: usize = 32;

impl SessionActor {
    /// Inline arguments, or a blob plus preview; also returns the blob for the approval.
    pub(super) async fn place_args(
        &self,
        json: &str,
    ) -> Result<(ArgsContent, Option<BlobRef>), Error> {
        match place_args(json) {
            ContentPlacement::Inline(args) => Ok((args, None)),
            ContentPlacement::NeedsBlob { preview } => {
                let blob = self.ports.blobs.put_text(json.to_owned()).await?;
                Ok((
                    ArgsContent::Blob {
                        blob: blob.clone(),
                        preview,
                    },
                    Some(blob),
                ))
            }
        }
    }

    /// `ApprovalRequested` with the args preview, and the timeout from session policy.
    pub(super) async fn approval_event(
        &self,
        turn: TurnId,
        approval: ApprovalId,
        tool_call: ToolCallId,
        tool_name: &ToolName,
        effects: EffectSet,
        args: &ToolArgs,
    ) -> Result<(ApprovalRequested, Option<Instant>), Error> {
        let (_, args_blob) = self.place_args(args.as_str()).await?;
        let timeout = self
            .session
            .state()
            .policy()
            .approval_timeout()
            .map(|timeout| Duration::from_millis(timeout.as_millis()));
        let timeout_at = match timeout {
            Some(timeout) => Some(super::super::now()?.checked_add(timeout).ok_or_else(|| {
                session_runtime_err!(Internal, "approval timeout is out of range")
            })?),
            None => None,
        };
        #[cfg(test)]
        let timeout = timeout.and(self.faults.approval_timeout).or(timeout);
        let event = ApprovalRequested {
            approval_id: approval,
            turn_id: turn,
            tool_call_id: tool_call,
            tool_name: BoundedText::truncated(tool_name.as_str()),
            effects,
            args_preview: BoundedText::truncated(args.as_str()),
            args: args_blob,
            timeout_at,
        };
        Ok((event, timeout.map(|timeout| Instant::now() + timeout)))
    }

    /// `ToolCallCompleted` with the output blob and the diff written as a blob first.
    pub(super) async fn completed_event(
        &self,
        turn: TurnId,
        tool_call: ToolCallId,
        status: ToolStatus,
        outcome: &ToolOutcome,
        duration: Option<Duration>,
        partial_effects: Effects,
    ) -> Result<ToolCallCompleted, Error> {
        let output = outcome.output().map(blob_from_agent).transpose()?;
        let diff = match outcome.diff() {
            Some((diff, summary)) => Some(write_diff(&*self.ports.blobs, diff, summary).await?),
            None => None,
        };
        Ok(ToolCallCompleted {
            turn_id: turn,
            tool_call_id: tool_call,
            status,
            exit_code: outcome.exit_code(),
            summary: BoundedText::truncated(outcome.summary()),
            output,
            output_preview: BoundedText::truncated(outcome.output_preview()),
            output_truncated: outcome.truncated(),
            diff,
            duration_ms: duration.map(millis),
            partial_effects,
        })
    }
}

fn blob_from_agent(blob: &agent::BlobRef) -> Result<BlobRef, Error> {
    let media_type = MediaType::new(blob.media_type())
        .map_err(|source| session_runtime_err!(Blob, "tool blob media type is invalid", source))?;
    Ok(BlobRef {
        digest: *blob.digest(),
        size: blob.size(),
        media_type,
    })
}

/// Writes the full diff as unified text and returns its inline summary.
async fn write_diff(
    blobs: &dyn SessionBlobs,
    diff: &StructuredDiff,
    summary: &agent::DiffSummary,
) -> Result<DiffSummary, Error> {
    let media_type = MediaType::new(TEXT_MEDIA_TYPE)
        .map_err(|source| session_runtime_err!(Internal, "invalid media type", source))?;
    let blob = blobs.put(media_type, unified(diff).into_bytes()).await?;
    let files = summary
        .files
        .iter()
        .take(MAX_DIFF_FILES)
        .map(|file| DiffFile {
            path: BoundedText::truncated(&file.path),
            change: change_to_record(file.change),
            insertions: file.insertions,
            deletions: file.deletions,
        })
        .collect();
    let files = BoundedVec::new(files)
        .map_err(|source| session_runtime_err!(Internal, "diff summary is too long", source))?;
    Ok(DiffSummary {
        blob,
        files,
        files_total: summary.files_total,
        insertions: summary.insertions,
        deletions: summary.deletions,
    })
}

const fn change_to_record(change: FileChange) -> event_records::FileChange {
    match change {
        FileChange::Added => event_records::FileChange::Added,
        FileChange::Modified => event_records::FileChange::Modified,
        FileChange::Deleted => event_records::FileChange::Deleted,
        FileChange::Renamed => event_records::FileChange::Renamed,
    }
}

/// Renders a structured diff as unified diff text.
pub(super) fn unified(diff: &StructuredDiff) -> String {
    let mut text = String::new();
    for file in &diff.files {
        let old = file.old_path.as_deref().unwrap_or(&file.path);
        let (from, to) = match file.change {
            FileChange::Added => ("/dev/null".to_owned(), format!("b/{}", file.path)),
            FileChange::Deleted => (format!("a/{old}"), "/dev/null".to_owned()),
            FileChange::Modified | FileChange::Renamed => {
                (format!("a/{old}"), format!("b/{}", file.path))
            }
        };
        let _infallible = writeln!(text, "--- {from}\n+++ {to}");
        for hunk in &file.hunks {
            let _infallible = writeln!(
                text,
                "@@ -{},{} +{},{} @@",
                hunk.old_start, hunk.old_len, hunk.new_start, hunk.new_len
            );
            for line in &hunk.lines {
                let mark = match line.op {
                    LineOp::Context => ' ',
                    LineOp::Insert => '+',
                    LineOp::Delete => '-',
                };
                let _infallible = writeln!(text, "{mark}{}", line.text);
            }
        }
    }
    text
}
