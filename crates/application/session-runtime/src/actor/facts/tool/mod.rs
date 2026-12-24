//! Tool facts as events: arguments, approvals, outputs and diffs (S3-1 §2.13).
use crate::prelude::*;

use std::{fmt::Write as _, time::Duration};

use agent::{FileChange, LineOp, ResultBody, StructuredDiff, ToolOutcome, Truncation};
use session::{
    ApprovalRequested, ContentPlacement, SpoolOwner, ToolCallCompleted, place_args,
    re_exports::{
        ArgsContent, BlobRef, BoundedText, BoundedVec, DiffFile, DiffSummary, Effects, MediaType,
        SeenFilesUpdate, ToolCallId, ToolCapture, ToolStatus, TurnId,
    },
};
use tokio::time::Instant;
use turn_engine::TurnFact;

use crate::{SessionBlobs, ports::TEXT_MEDIA_TYPE};

use super::super::{SessionActor, millis};

/// Diff files listed inline; the blob holds all of them.
const MAX_DIFF_FILES: usize = 32;

/// Largest unified text of a diff that an approval carries.
const MAX_PROPOSED_DIFF_BYTES: usize = 1024 * 1024;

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
        fact: TurnFact,
    ) -> Result<(ApprovalRequested, Option<Instant>), Error> {
        let TurnFact::ApprovalRequested {
            approval,
            tool_call,
            tool_name,
            effects,
            args,
            diff,
            remember_scopes,
        } = fact
        else {
            return Err(session_runtime_err!(Internal, "not an approval request"));
        };
        let row = self
            .read(self.db.tool_call(tool_call), "approval request read failed")
            .await?
            .ok_or_else(|| session_runtime_err!(Internal, "approval tool request unavailable"))?;
        let args_digest = session::re_exports::BlobDigest::of(args.as_str().as_bytes());
        let args_size = args.as_str().len() as u64;
        if row.args_digest != args_digest
            || row.args_size != args_size
            || row.tool_name.as_str() != tool_name.as_str()
            || row.effects != effects
        {
            return Err(session_runtime_err!(
                Internal,
                "approval arguments differ from request"
            ));
        }
        let args_preview = BoundedText::truncated(args.as_str());
        let args_blob = match row.args {
            ArgsContent::Blob { blob, .. } => Some(blob),
            // An approval holds fewer bytes inline than the call does.
            ArgsContent::Inline(text) if text.len() > args_preview.len() => {
                Some(self.ports.blobs.put_text(text.into_string()).await?)
            }
            ArgsContent::Inline(_) => None,
        };
        let proposed_diff = match diff {
            Some(diff) => propose_diff(&*self.ports.blobs, &diff).await?,
            None => None,
        };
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
            args_preview,
            args: args_blob,
            args_digest,
            args_size,
            environment: row.environment,
            remember_scopes,
            timeout_at,
            proposed_diff,
        };
        Ok((event, timeout.map(|timeout| Instant::now() + timeout)))
    }

    /// The environment the open call was requested with.
    pub(super) fn call_environment(
        &self,
        tool_call: ToolCallId,
    ) -> Option<session::re_exports::EnvironmentIdentity> {
        self.session
            .state()
            .running()?
            .tools()
            .get(&tool_call)?
            .environment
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
            Some((diff, summary)) => {
                Some(write_diff(&*self.ports.blobs, unified(diff), summary).await?)
            }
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
            child_digest: None,
            capture: None,
            result: None,
            store_manifest: None,
            seen_files: SeenFilesUpdate::Unchanged,
            environment: self.call_environment(tool_call),
        })
    }
    /// Places the native result itself, including raw capture when the command preview was lossy.
    pub(super) async fn capture_result(
        &self,
        event: &mut ToolCallCompleted,
        outcome: &ToolOutcome,
        launched: bool,
        reported: Option<ToolCapture>,
    ) -> Result<(), Error> {
        use event_records::{CaptureLoss, CaptureState};
        if launched && let Some(result) = outcome.result() {
            event.result = Some(result::place(&*self.ports.blobs, result).await?);
        }
        if let Some(result) = outcome.result()
            && let Some(body) = result.body()
        {
            let raw = result.raw_output();
            let native_loss = result.body_truncation() == Truncation::Truncated;
            let mut inline = None;
            let size = match body {
                ResultBody::Blob(blob) => {
                    event.output = Some(blob_from_agent(blob)?);
                    blob.size()
                }
                ResultBody::Text(_) if raw.is_some_and(|raw| raw.is_lossy()) => {
                    let owner = SpoolOwner::ToolCall(event.tool_call_id);
                    let Some(spool) = self.spooled_outputs(&[owner]).await.pop() else {
                        event.output = None;
                        event.capture = Some(missing_capture());
                        return Ok(());
                    };
                    let size = spool.output.size;
                    event.output = Some(spool.output);
                    size
                }
                ResultBody::Text(text) => {
                    match BoundedText::new(text) {
                        Ok(text) => {
                            event.output = None;
                            inline = Some(text);
                        }
                        Err(_) => {
                            event.output = Some(self.ports.blobs.put_text(text.clone()).await?)
                        }
                    }
                    text.len() as u64
                }
            };
            event.capture = Some(ToolCapture {
                state: if native_loss {
                    CaptureState::Capped
                } else {
                    CaptureState::Complete
                },
                retained_start: 0,
                retained_bytes: size,
                total_bytes: if native_loss {
                    raw.map(|raw| raw.total_bytes())
                } else {
                    Some(size)
                },
                loss: native_loss.then_some(CaptureLoss::Limit),
                inline,
            });
            return Ok(());
        }
        if reported.is_some() {
            event.capture = reported;
            return Ok(());
        }
        if !launched || event.status == ToolStatus::Ok {
            return Ok(());
        }
        if let Some(spool) = self
            .spooled_outputs(&[SpoolOwner::ToolCall(event.tool_call_id)])
            .await
            .pop()
        {
            event.capture = Some(ToolCapture {
                state: CaptureState::Incomplete,
                retained_start: 0,
                retained_bytes: spool.output.size,
                total_bytes: None,
                loss: Some(CaptureLoss::Interrupted),
                inline: None,
            });
            event.output = Some(spool.output);
            event.output_preview = spool.preview;
            event.output_truncated = true;
        } else {
            event.capture = Some(missing_capture());
        }
        Ok(())
    }
}

mod result;

fn missing_capture() -> ToolCapture {
    ToolCapture {
        state: event_records::CaptureState::Missing,
        retained_start: 0,
        retained_bytes: 0,
        total_bytes: None,
        loss: Some(event_records::CaptureLoss::Unavailable),
        inline: None,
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

/// Stores the diff an approval shows; `None` when it is too long to read there.
async fn propose_diff(
    blobs: &dyn SessionBlobs,
    diff: &StructuredDiff,
) -> Result<Option<DiffSummary>, Error> {
    let text = unified(diff);
    if text.len() > MAX_PROPOSED_DIFF_BYTES {
        return Ok(None);
    }
    let summary = agent::DiffSummary::of(diff);
    write_diff(blobs, text, &summary).await.map(Some)
}

/// Writes the unified text of a diff and returns its inline summary.
async fn write_diff(
    blobs: &dyn SessionBlobs,
    text: String,
    summary: &agent::DiffSummary,
) -> Result<DiffSummary, Error> {
    let media_type = MediaType::new(TEXT_MEDIA_TYPE)
        .map_err(|source| session_runtime_err!(Internal, "invalid media type", source))?;
    let blob = blobs.put(media_type, text.into_bytes()).await?;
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
