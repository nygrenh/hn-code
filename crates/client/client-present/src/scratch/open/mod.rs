//! One opened scratch folder or file: what to read next and what to show meanwhile.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::SessionId;
use client_state::view::{
    IntentFailure, IntentReply, IntentStatus, MAX_SCRATCH_ENTRIES, Q, ReadRequest,
    RpcFailureDetail, ScratchContents, ScratchCursor, ScratchEntryView, ScratchFile,
    ScratchFileStep, ScratchKind, ScratchPageView, ScratchProblem,
};

/// The entries of a folder that were read, in the byte order of their names.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScratchFolder {
    entries: Vec<ScratchEntryView>,
    next: Option<ScratchCursor>,
}

impl ScratchFolder {
    /// The entries.
    pub fn entries(&self) -> &[ScratchEntryView] {
        &self.entries
    }

    /// Whether the folder has entries that were not read.
    pub const fn has_more(&self) -> bool {
        self.next.is_some()
    }
}

/// What was read last. It stays while something newer is read.
#[derive(Clone, Debug)]
pub enum ScratchShown {
    /// A folder.
    Folder(ScratchFolder),
    /// A file, or its start.
    File(Arc<ScratchContents>),
}

/// What an opened path needs next.
#[derive(Clone, Debug)]
pub enum ScratchStep {
    /// Send this read and pass on what became of it.
    Read(ReadRequest),
    /// [`ScratchOpen::shown`] is new.
    Done,
    /// The read ended without an answer; what was shown before stays.
    Failed(IntentFailure),
}

/// A read that is under way.
#[derive(Debug)]
enum Reading {
    Folder {
        folder: ScratchFolder,
        /// Reads on until this many entries are known.
        wanted: usize,
    },
    File(Box<ScratchFile>),
}

/// One path of a session's scratch folder, read part by part.
///
/// Sans-I/O: the caller sends each read, one at a time, and ignores answers to older ones.
#[derive(Debug)]
pub struct ScratchOpen {
    session: Q<SessionId>,
    path: String,
    is_folder: bool,
    /// Whether this start already learned that the path is of the other kind.
    turned: bool,
    chunk: u32,
    /// Bytes of a file to read at first, and at each refresh at least.
    bytes: u64,
    page: u16,
    reading: Option<Reading>,
    /// The reader of the shown file, which knows its version.
    reader: Option<Box<ScratchFile>>,
    shown: Option<ScratchShown>,
}

impl ScratchOpen {
    /// Prepares to read `path`, which is empty for the scratch folder itself. A wrong `kind`
    /// corrects itself. `chunk` is the master's limit for one part and `bytes` how much of a
    /// file to read at first.
    pub fn new(
        session: Q<SessionId>,
        path: String,
        kind: ScratchKind,
        chunk: u32,
        bytes: u64,
    ) -> Self {
        Self {
            session,
            is_folder: path.is_empty() || kind == ScratchKind::Folder,
            path,
            turned: false,
            chunk,
            bytes,
            page: u16::try_from(MAX_SCRATCH_ENTRIES).unwrap_or(u16::MAX),
            reading: None,
            reader: None,
            shown: None,
        }
    }

    /// Lists at most `entries` at a time.
    #[must_use]
    pub const fn page(mut self, entries: u16) -> Self {
        self.page = entries;
        self
    }

    /// Takes the master's limit for one part, which a new connection may change.
    pub const fn set_chunk(&mut self, chunk: u32) {
        self.chunk = chunk;
    }

    /// The session.
    pub const fn session(&self) -> Q<SessionId> {
        self.session
    }

    /// The path; empty for the scratch folder itself.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether the path is, or is taken for, a folder.
    pub const fn is_folder(&self) -> bool {
        self.is_folder
    }

    /// What was read last.
    pub const fn shown(&self) -> Option<&ScratchShown> {
        self.shown.as_ref()
    }

    /// Whether a read is under way.
    pub const fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Reads the path from its start, as far as it is shown now.
    pub fn start(&mut self) -> ScratchStep {
        self.turned = false;
        self.begin(0)
    }

    /// Reads from the start as far as shown now, and `extra` bytes of a file more.
    fn begin(&mut self, extra: u64) -> ScratchStep {
        if self.is_folder {
            let wanted = match &self.shown {
                Some(ScratchShown::Folder(folder)) => folder.entries.len(),
                Some(ScratchShown::File(_)) | None => 0,
            };
            return self.list(ScratchFolder::default(), wanted);
        }
        let held = match &self.shown {
            Some(ScratchShown::File(contents)) => len(contents),
            Some(ScratchShown::Folder(_)) | None => 0,
        };
        let bytes = self.bytes.max(held.saturating_add(extra));
        let reader = ScratchFile::new(self.session, self.path.clone(), self.chunk, bytes);
        let Ok(mut reader) = reader else {
            return ScratchStep::Failed(IntentFailure::InvalidRequest {
                field: String::from("len"),
            });
        };
        let step = reader.start();
        self.read_file(Box::new(reader), step)
    }

    /// Reads the next page of a folder, or up to `bytes` more of a file.
    pub fn more(&mut self, bytes: u64) -> ScratchStep {
        match (self.shown.clone(), self.reader.take()) {
            (Some(ScratchShown::Folder(folder)), _) if folder.has_more() => {
                let wanted = folder.entries.len() + 1;
                self.list(folder, wanted)
            }
            (Some(ScratchShown::File(contents)), Some(mut reader)) => {
                let step = reader.resume(&contents, len(&contents).saturating_add(bytes));
                self.read_file(reader, step)
            }
            // A failed read lost the version, so the file is read from its start again.
            _ => {
                self.turned = false;
                self.begin(bytes)
            }
        }
    }

    /// Takes what became of the read in flight; `None` while it still runs.
    pub fn settle(&mut self, status: &IntentStatus) -> Option<ScratchStep> {
        match status {
            IntentStatus::Queued | IntentStatus::Uncertain => None,
            IntentStatus::Completed(reply) => Some(self.answered(reply)),
            IntentStatus::Failed(failure) => Some(self.failed(failure.clone())),
            IntentStatus::Conflict(rpc) => Some(self.failed(IntentFailure::Conflict(rpc.clone()))),
        }
    }

    /// Forgets the read in flight; what is shown stays.
    pub fn cancel(&mut self) {
        self.reading = None;
    }

    /// Takes the reply to the read in flight.
    pub fn answered(&mut self, reply: &IntentReply) -> ScratchStep {
        match (self.reading.take(), reply) {
            (Some(Reading::Folder { folder, wanted }), IntentReply::ScratchPage(page)) => {
                self.listed(folder, wanted, page)
            }
            (Some(Reading::File(mut reader)), IntentReply::ScratchChunk(chunk)) => {
                match reader.push(chunk.clone()) {
                    Ok(step) => self.read_file(reader, step),
                    Err(_misfit) => ScratchStep::Failed(IntentFailure::MalformedResponse),
                }
            }
            _ => ScratchStep::Failed(IntentFailure::MalformedResponse),
        }
    }

    /// Ends the read in flight, starts it over, or reads the path as what it is.
    pub fn failed(&mut self, failure: IntentFailure) -> ScratchStep {
        let other_kind = match (&failure, self.is_folder) {
            (IntentFailure::Rejected(rpc), folder) => {
                rpc.detail
                    == RpcFailureDetail::Scratch(if folder {
                        ScratchProblem::NotFolder
                    } else {
                        ScratchProblem::IsFolder
                    })
            }
            _ => false,
        };
        let reading = self.reading.take();
        if other_kind && !self.turned && !self.path.is_empty() {
            self.turned = true;
            self.is_folder = !self.is_folder;
            return self.begin(0);
        }
        let Some(Reading::File(mut reader)) = reading else {
            return ScratchStep::Failed(failure);
        };
        match reader.failed(failure) {
            Ok(step) => self.read_file(reader, step),
            Err(failure) => ScratchStep::Failed(failure),
        }
    }

    fn list(&mut self, folder: ScratchFolder, wanted: usize) -> ScratchStep {
        let read = ReadRequest::ListScratch {
            session: self.session,
            path: self.path.clone(),
            after: folder.next.clone(),
            limit: self.page,
        };
        self.reading = Some(Reading::Folder { folder, wanted });
        ScratchStep::Read(read)
    }

    fn listed(
        &mut self,
        mut folder: ScratchFolder,
        wanted: usize,
        page: &ScratchPageView,
    ) -> ScratchStep {
        folder.entries.extend_from_slice(&page.entries);
        folder.next.clone_from(&page.next);
        // A page may be empty and still not be the last one.
        if folder.has_more() && folder.entries.len() < wanted.max(1) {
            return self.list(folder, wanted);
        }
        self.reader = None;
        self.shown = Some(ScratchShown::Folder(folder));
        ScratchStep::Done
    }

    fn read_file(&mut self, reader: Box<ScratchFile>, step: ScratchFileStep) -> ScratchStep {
        match step {
            ScratchFileStep::Read(read) => {
                self.reading = Some(Reading::File(reader));
                ScratchStep::Read(read)
            }
            ScratchFileStep::Done(contents) => {
                self.reader = Some(reader);
                self.shown = Some(ScratchShown::File(Arc::new(contents)));
                ScratchStep::Done
            }
        }
    }
}

fn len(contents: &ScratchContents) -> u64 {
    u64::try_from(contents.data().len()).unwrap_or(u64::MAX)
}
