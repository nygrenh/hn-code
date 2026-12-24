//! File requests of the helper: reads and scratch through the port, project writes as children.
use crate::prelude::*;

use agent::{FileAccess, ScriptFiles, re_exports::BoxFuture};
use frame_protocol::{
    FileAccess as SeenAccess, FileFailure, FileFailureKind, FilePath, FileRequest, FileValue,
    FilesStart, Message,
};
use futures_util::FutureExt;
use tokio::io::{AsyncRead, AsyncWrite};

use super::{Run, Stop, broken, failures::Failure, lost};
use crate::effects::Intent;
use plan::Plan;
pub(super) use write::{Writing, is_file_call};

mod convert;
mod plan;
mod text;
mod write;

/// A tool whose unfinished calls keep project writes out.
pub(super) const RUN_COMMAND: &str = "run_command";

/// Why a write that never started did not happen.
pub(super) const ENDED: &str = "the script ended first";

type Answer = Result<FileValue, FileFailure>;

/// The file request that the suspended script waits for.
pub(super) enum Filing<'a> {
    /// Served by the port.
    Asked {
        request_id: u64,
        answer: BoxFuture<'a, Answer>,
    },
    /// Served by a `write` child.
    Write(Writing),
}

/// Waits for the port's answer; never ends while there is none to wait for.
pub(super) async fn answered(filing: &mut Option<Filing<'_>>) -> (u64, Answer) {
    match filing {
        Some(Filing::Asked { request_id, answer }) => (*request_id, answer.await),
        _ => std::future::pending().await,
    }
}

/// The folders as the helper gets them.
pub(super) fn start(files: &dyn ScriptFiles) -> Result<FilesStart, Error> {
    let folders = files.folders();
    let path = |path: &str| {
        FilePath::try_new(path)
            .map_err(|error| script_err!(InvalidValue, "a script folder is unusable", error))
    };
    Ok(FilesStart {
        project_root: path(&folders.project)?,
        scratch_root: path(&folders.scratch)?,
        access: match folders.access {
            FileAccess::ReadOnly => SeenAccess::ReadOnly,
            FileAccess::ScratchOnly => SeenAccess::ScratchOnly,
            FileAccess::ReadWrite => SeenAccess::ReadWrite,
        },
    })
}

impl<'a, R, W> Run<'a, R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    /// Starts to serve a file request; [`Run::step`] gives the answer.
    pub(super) fn file(
        &mut self,
        request_id: u64,
        range: SourceRange,
        request: FileRequest,
    ) -> Result<(), Stop> {
        // A helper that was told of no folders asks for none.
        let files = self
            .context
            .files()
            .filter(|_| !is_file_call(request_id))
            .ok_or_else(broken)?;
        range
            .validate_source(self.context.source().as_str())
            .map_err(|error| lost(&script_err!(Protocol, "a file range is invalid", error)))?;
        let refused = match plan::plan(files, request) {
            Ok(Plan::Ask(asked)) => {
                let answer = asked.answer(files, self.context.cancellation().clone());
                self.filing = Some(Filing::Asked { request_id, answer });
                return Ok(());
            }
            Ok(Plan::Write { path, data }) => {
                match self.write_project(Writing::new(request_id, path, &data), data, range) {
                    Ok(()) => return Ok(()),
                    Err(failure) => failure,
                }
            }
            Err(failure) => failure,
        };
        self.filing = Some(Filing::Asked {
            request_id,
            answer: std::future::ready(Err(refused)).boxed(),
        });
        Ok(())
    }

    /// Queues a project write behind the calls the script already made.
    fn write_project(
        &mut self,
        writing: Writing,
        data: frame_protocol::FileData,
        range: SourceRange,
    ) -> Result<(), FileFailure> {
        if !self.catalog.contains(write::NAME) {
            return Err(text::no_write_tool());
        }
        let queued = |intent: &Intent| intent.name == RUN_COMMAND;
        if !self.commands.is_empty() || self.intents.queued().any(queued) {
            return Err(text::command_active(writing.path()));
        }
        let intent = writing.intent(data, range)?;
        self.intents
            .offer(intent)
            .map_err(|_full| text::too_many_calls(writing.path()))?;
        self.filing = Some(Filing::Write(writing));
        Ok(())
    }

    /// Whether the project write that the script waits for is over.
    pub(super) fn write_ended(&self) -> bool {
        matches!(&self.filing, Some(Filing::Write(writing)) if self.ready.contains_key(&writing.call_id()))
    }

    /// Takes the pending project write once its child is over.
    pub(super) fn written(&mut self) -> Option<Message> {
        let Some(Filing::Write(writing)) = &self.filing else {
            return None;
        };
        let ready = self.ready.remove(&writing.call_id())?;
        self.failures.answered();
        if ready.child {
            self.children.deliver(ready.kind);
        }
        let result = match ready.result.result {
            Ok(_) => Ok(writing.value()),
            Err(error) => {
                let text = write::reason(&error.message);
                self.failures
                    .add(Failure::new(write::NAME, writing.path(), text));
                Err(text::failure(FileFailureKind::Other, text))
            }
        };
        let request_id = writing.request_id();
        self.filing = None;
        Some(Message::FileResult { request_id, result })
    }
}
