//! A scratch folder that answers the reads the app sends.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::sync::Arc;

use client_present::{ScratchOpen, ScratchShown, ScratchStep};
use client_state::re_exports::{MasterId, SessionId, Timestamp};
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Q, ReadRequest,
    RpcCode, RpcFailure, RpcFailureDetail, ScratchChunkView, ScratchContents, ScratchCursor,
    ScratchEntryView, ScratchKind, ScratchName, ScratchPageView, ScratchProblem, ScratchStamp,
};

use crate::app::{App, Message};
use crate::files::{FileText, FilesMsg};

use super::live::Recorder;

mod text;

/// Files and folders by path; the folder itself has no name.
#[derive(Clone, Debug, Default)]
pub(in crate::tests) struct Folder {
    pub(in crate::tests) files: BTreeMap<String, Vec<u8>>,
    /// Entries that are only listed, by the folder they are in.
    pub(in crate::tests) odd: Vec<(String, ScratchEntryView)>,
    /// Answers every read instead.
    pub(in crate::tests) refusal: Option<IntentFailure>,
    /// Names the version of every file.
    pub(in crate::tests) version: u8,
}

pub(in crate::tests) fn refused(problem: ScratchProblem) -> IntentFailure {
    failed(RpcFailureDetail::Scratch(problem))
}

pub(in crate::tests) fn failed(detail: RpcFailureDetail) -> IntentFailure {
    IntentFailure::Rejected(RpcFailure {
        code: RpcCode::InvalidRequest,
        message: String::new(),
        detail,
        retry_after_ms: None,
    })
}

pub(in crate::tests) fn entry(name: ScratchName, kind: ScratchKind, size: u64) -> ScratchEntryView {
    ScratchEntryView {
        name,
        kind,
        is_link: false,
        size,
        modified: Timestamp::from_unix_millis(1_700_000_000_000).ok(),
    }
}

impl Folder {
    pub(in crate::tests) fn with(mut self, path: &str, data: impl Into<Vec<u8>>) -> Self {
        self.files.insert(path.to_owned(), data.into());
        self
    }

    pub(in crate::tests) fn reply(&self, read: &ReadRequest) -> IntentStatus {
        if let Some(refusal) = &self.refusal {
            return IntentStatus::Failed(refusal.clone());
        }
        let reply = match read {
            ReadRequest::ListScratch {
                path, after, limit, ..
            } => self.list(path, after.as_ref(), usize::from(*limit)),
            ReadRequest::ReadScratch {
                path,
                offset,
                len,
                stamp,
                ..
            } => self.read(path, *offset, *len, *stamp),
            other => panic!("not a scratch read: {other:?}"),
        };
        match reply {
            Ok(reply) => IntentStatus::Completed(reply),
            Err(problem) => IntentStatus::Failed(refused(problem)),
        }
    }

    fn list(
        &self,
        path: &str,
        after: Option<&ScratchCursor>,
        limit: usize,
    ) -> Result<IntentReply, ScratchProblem> {
        if self.files.contains_key(path) {
            return Err(ScratchProblem::NotFolder);
        }
        let inside = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        let mut found: BTreeMap<String, ScratchEntryView> = BTreeMap::new();
        for (file, data) in &self.files {
            let Some(rest) = file.strip_prefix(&inside) else {
                continue;
            };
            let (name, kind, size) = match rest.split_once('/') {
                Some((name, _)) => (name, ScratchKind::Folder, 0),
                None => (rest, ScratchKind::File, data.len() as u64),
            };
            let exact = ScratchName::Exact(name.to_owned());
            found.insert(name.to_owned(), entry(exact, kind, size));
        }
        for (folder, odd) in &self.odd {
            if folder == path {
                found.insert(odd.name.as_str().to_owned(), odd.clone());
            }
        }
        if found.is_empty() && !path.is_empty() {
            return Err(ScratchProblem::Missing);
        }
        let start = after.map_or(0, |after| {
            let bytes = after.as_bytes().try_into().expect("two bytes");
            usize::from(u16::from_le_bytes(bytes))
        });
        let end = found.len().min(start + limit);
        let next = u16::try_from(end).unwrap_or(u16::MAX).to_le_bytes();
        Ok(IntentReply::ScratchPage(ScratchPageView {
            entries: found.values().skip(start).take(limit).cloned().collect(),
            next: (end < found.len()).then(|| ScratchCursor::from_bytes(next.to_vec())),
        }))
    }

    fn read(
        &self,
        path: &str,
        offset: u64,
        len: u32,
        stamp: Option<ScratchStamp>,
    ) -> Result<IntentReply, ScratchProblem> {
        let Some(data) = self.files.get(path) else {
            let inside = format!("{path}/");
            return Err(if self.files.keys().any(|file| file.starts_with(&inside)) {
                ScratchProblem::IsFolder
            } else {
                ScratchProblem::Missing
            });
        };
        let version = ScratchStamp::from_bytes([self.version; 32]);
        if stamp.is_some_and(|stamp| stamp != version) {
            return Err(ScratchProblem::Changed);
        }
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let end = data.len().min(start + len as usize);
        Ok(IntentReply::ScratchChunk(ScratchChunkView {
            offset,
            total_size: data.len() as u64,
            stamp: version,
            data: data[start..end].to_vec(),
            last: end == data.len(),
        }))
    }

    /// Answers every scratch read of the app, and lays files out, until nothing is left to do.
    pub(in crate::tests) fn serve(&self, app: &mut App, sent: &Recorder) {
        loop {
            let reads = reads(sent);
            if reads.is_empty() {
                break;
            }
            for (id, read) in reads {
                settle(app, id, self.reply(&read));
            }
        }
        lay(app);
    }
}

/// The scratch reads sent since the last look.
pub(in crate::tests) fn reads(sent: &Recorder) -> Vec<(IntentId, ReadRequest)> {
    let sent = sent.take_ids().into_iter();
    sent.filter_map(|(id, intent)| match intent {
        Intent::Read(
            read @ (ReadRequest::ListScratch { .. } | ReadRequest::ReadScratch { .. }),
        ) => Some((id, read)),
        _ => None,
    })
    .collect()
}

pub(in crate::tests) fn settle(app: &mut App, id: IntentId, status: IntentStatus) {
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

/// Does what the dropped layout task would have done.
pub(in crate::tests) fn lay(app: &mut App) {
    if let Some((contents, columns)) = app.layers.files_mut().and_then(|page| page.laying()) {
        let text = Arc::new(FileText::new(contents, columns));
        drop(app.update(Message::Files(FilesMsg::Laid(text))));
    }
}

/// `data` as it is read when at most `most` bytes are wanted.
pub(in crate::tests) fn contents(data: &[u8], most: u64) -> Arc<ScratchContents> {
    let folder = Folder::default().with("f", data);
    let session = Q::new(
        MasterId::from_bytes([1; 32]),
        SessionId::from_bytes([1; 16]),
    );
    let mut open = ScratchOpen::new(session, "f".into(), ScratchKind::File, 1 << 15, most);
    let mut step = open.start();
    while let ScratchStep::Read(read) = step {
        step = open.settle(&folder.reply(&read)).expect("a final answer");
    }
    match open.shown() {
        Some(ScratchShown::File(contents)) => Arc::clone(contents),
        other => panic!("a file, got {other:?}"),
    }
}
