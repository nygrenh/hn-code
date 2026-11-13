//! Status and diff inspection with a sink for large diffs.
use crate::prelude::*;

use super::invalid_output;
use crate::git::{Consumer, Stdout, os};
use base::BoxFuture;
use worktree::{
    DiffLimits, DiffOutput, DiffRequest, InspectRequest, Inspection, OperationControl, OutputSink,
    StatusEntry, WorkspaceStatus,
};

/// Bytes of status output kept before the list is cut.
const STATUS_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

impl GitWorkspace {
    pub(super) async fn inspect_worktree(
        &self,
        request: &InspectRequest,
        sink: &mut dyn OutputSink,
        control: &OperationControl,
    ) -> Result<Inspection, Error> {
        let path = request.worktree().as_path();
        self.require_worktree(path).await?;
        let head = self.head(path, control).await?;
        let output = self
            .git
            .run(
                path,
                &[
                    os("status"),
                    os("--porcelain=v1"),
                    os("-z"),
                    os("--untracked-files=all"),
                ],
                control,
                Stdout::Truncate(STATUS_OUTPUT_BYTES),
            )
            .await?;
        if !output.status.success() {
            return Err(worktree_git_err!(Git, "git status failed"));
        }
        let status = parse_status(
            &output.stdout,
            output.truncated,
            request.max_status_entries(),
        )?;
        let diff = match request.diff() {
            DiffRequest::Skip => DiffOutput::Skipped,
            DiffRequest::AgainstBase { base, limits } => {
                if self
                    .verify_commit(path, base.as_str(), control)
                    .await?
                    .is_none()
                {
                    return Err(worktree_git_err!(NotFound, "diff base does not exist"));
                }
                let mut collector = DiffCollector::new(*limits, sink);
                let output = self
                    .git
                    .run(
                        path,
                        &[
                            os("diff"),
                            os("--no-ext-diff"),
                            os("--no-textconv"),
                            os("--no-color"),
                            os(base.as_str()),
                            os("--"),
                        ],
                        control,
                        Stdout::Consume(&mut collector),
                    )
                    .await?;
                if !output.status.success() {
                    return Err(worktree_git_err!(Git, "git diff failed"));
                }
                collector.finish()
            }
        };
        Ok(Inspection::new(head, status, diff))
    }
}

/// Parses `status --porcelain=v1 -z`; a cut buffer drops its partial last entry.
fn parse_status(output: &[u8], cut: bool, max_entries: usize) -> Result<WorkspaceStatus, Error> {
    let mut fields: Vec<&[u8]> = output.split(|byte| *byte == 0).collect();
    // The final field is empty after a complete list, or partial after a cut.
    fields.pop();
    let mut entries = Vec::new();
    let mut fields = fields.into_iter();
    while let Some(field) = fields.next() {
        let (Some(&x), Some(&y), Some(&b' '), Some(path)) =
            (field.first(), field.get(1), field.get(2), field.get(3..))
        else {
            return Err(worktree_git_err!(Git, "git status output is malformed"));
        };
        let original = if [x, y].iter().any(|code| matches!(code, b'R' | b'C')) {
            let Some(original) = fields.next() else {
                break;
            };
            Some(String::from_utf8_lossy(original).into_owned())
        } else {
            None
        };
        if entries.len() == max_entries {
            return Ok(WorkspaceStatus::truncated(entries));
        }
        let path = String::from_utf8_lossy(path).into_owned();
        entries.push(StatusEntry::new([x, y], path, original).map_err(invalid_output)?);
    }
    Ok(if cut {
        WorkspaceStatus::truncated(entries)
    } else {
        WorkspaceStatus::complete(entries)
    })
}

/// Keeps a diff inline until it outgrows the inline bound, then streams it to
/// the sink up to the total bound.
struct DiffCollector<'s> {
    limits: DiffLimits,
    sink: &'s mut dyn OutputSink,
    head: Vec<u8>,
    spilled: bool,
    written: u64,
    truncated: bool,
}

impl<'s> DiffCollector<'s> {
    fn new(limits: DiffLimits, sink: &'s mut dyn OutputSink) -> Self {
        Self {
            limits,
            sink,
            head: Vec::new(),
            spilled: false,
            written: 0,
            truncated: false,
        }
    }

    async fn spill(&mut self, chunk: &[u8]) -> Result<(), Error> {
        let room = self.limits.max_bytes().saturating_sub(self.written);
        let take = usize::try_from(room).unwrap_or(usize::MAX).min(chunk.len());
        if take < chunk.len() {
            self.truncated = true;
        }
        let Some(part) = chunk.get(..take).filter(|part| !part.is_empty()) else {
            return Ok(());
        };
        self.sink
            .write(part)
            .await
            .map_err(|error| worktree_git_err!(Sink, "diff sink failed", error))?;
        self.written += part.len() as u64;
        Ok(())
    }

    fn finish(self) -> DiffOutput {
        if self.spilled {
            DiffOutput::Sunk {
                bytes: self.written,
                preview: utf8_prefix(&self.head),
                truncated: self.truncated,
            }
        } else {
            DiffOutput::Inline(String::from_utf8_lossy(&self.head).into_owned())
        }
    }
}

impl Consumer for DiffCollector<'_> {
    fn accept<'a>(&'a mut self, chunk: &'a [u8]) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let inline = self.limits.inline_bytes();
            if self.spilled {
                return self.spill(chunk).await;
            }
            if self.head.len() + chunk.len() <= inline {
                self.head.extend_from_slice(chunk);
                return Ok(());
            }
            self.spilled = true;
            let head = std::mem::take(&mut self.head);
            self.spill(&head).await?;
            self.spill(chunk).await?;
            // Keep the first inline-bound bytes as the preview.
            let room = inline.saturating_sub(head.len());
            self.head = head;
            self.head
                .extend_from_slice(chunk.get(..room.min(chunk.len())).unwrap_or_default());
            Ok(())
        })
    }
}

/// Lossy UTF-8 of `bytes`, dropping a multi-byte character cut at the end.
fn utf8_prefix(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(bytes.get(..error.valid_up_to()).unwrap_or_default())
                .into_owned()
        }
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}
