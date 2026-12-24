//! Scratch folder pages, and files read part by part from one version.
use hn_code_client_state::ErrorKind;
use hn_code_client_state::view::{
    Intent, IntentFailure, IntentReply, IntentStatus, MAX_SCRATCH_RESTARTS, ReadRequest,
    RpcFailure, RpcFailureDetail, ScratchChunkView, ScratchContents, ScratchCursor, ScratchFile,
    ScratchFileStep, ScratchKind, ScratchName, ScratchProblem,
};
use protocol::{
    ClientBody, End, ErrorDetail, InvalidRequestReason, NotFoundEntity, PreconditionCurrent,
    ScratchChunk, ScratchEntryW, ScratchNameW, ScratchPage, ServerBody, UnixMillis, WireBytes,
    WireDigest,
};

use crate::common::{Harness, qsession, statuses};
use crate::fixtures::request;

/// Sends `read` and answers it with `reply`.
fn answer(harness: &mut Harness, read: ReadRequest, reply: impl Into<ServerBody>) -> IntentStatus {
    let (id, effects) = harness.intent(Intent::Read(read));
    let (corr, _) = request(&effects, |body| {
        matches!(
            body,
            ClientBody::ListScratch(_) | ClientBody::ReadScratch(_)
        )
    });
    let effects = harness.reply(corr, reply.into());
    let found = statuses(&effects, id);
    let [status] = found.as_slice() else {
        panic!("one status, got {found:?}");
    };
    (*status).clone()
}

fn list(after: Option<ScratchCursor>, limit: u16) -> ReadRequest {
    ReadRequest::ListScratch {
        session: qsession(),
        path: "a/b".into(),
        after,
        limit,
    }
}

fn entry(name: &str, form: ScratchNameW) -> ScratchEntryW {
    ScratchEntryW {
        name: name.into(),
        form,
        kind: protocol::ScratchKind::FILE,
        is_link: false,
        size: 3,
        modified_ms: Some(UnixMillis(i64::MAX)),
    }
}

fn chunk(version: u8, offset: u64, data: &[u8], total_size: u64) -> ScratchChunk {
    ScratchChunk {
        offset,
        total_size,
        stamp: WireDigest::from_bytes([version; 32]),
        data: WireBytes::new(data.to_vec()),
        end: if offset + data.len() as u64 == total_size {
            End::Eof
        } else {
            End::More
        },
    }
}

fn changed() -> ServerBody {
    refusal(&ErrorDetail::PreconditionFailed {
        current: PreconditionCurrent::FileChanged.to_open().unwrap(),
    })
}

fn refusal(detail: &ErrorDetail) -> ServerBody {
    protocol::WireError::new(detail, "refused", None)
        .unwrap()
        .into()
}

#[test]
fn a_page_tells_which_names_can_be_opened_and_its_cursor_goes_back_unchanged() {
    let mut harness = Harness::ready();
    let status = answer(
        &mut harness,
        list(None, 2),
        ScratchPage {
            entries: vec![
                entry("plan.md", ScratchNameW::Exact),
                entry("x\u{FFFD}", ScratchNameW::Unusable),
            ],
            next: Some(WireBytes::new(vec![b'x', 0xFF])),
        },
    );
    let IntentStatus::Completed(IntentReply::ScratchPage(page)) = status else {
        panic!("a page, got {status:?}");
    };
    let names: Vec<_> = page
        .entries
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    assert_eq!(
        names,
        [
            ScratchName::Exact("plan.md".into()),
            ScratchName::Unusable("x\u{FFFD}".into())
        ]
    );
    let paths: Vec<_> = names.iter().map(|name| name.path_in("a/b")).collect();
    assert_eq!(paths, [Some("a/b/plan.md".into()), None]);
    assert_eq!(names[0].path_in(""), Some("plan.md".into()));
    // A time out of range costs the entry only its time.
    assert_eq!(
        (page.entries[0].kind, page.entries[0].modified),
        (ScratchKind::File, None)
    );
    let (_, effects) = harness.intent(Intent::Read(list(page.next, 2)));
    let (_, body) = request(&effects, |body| matches!(body, ClientBody::ListScratch(_)));
    let ClientBody::ListScratch(body) = body else {
        panic!("a listing");
    };
    assert_eq!(body.after, Some(WireBytes::new(vec![b'x', 0xFF])));
}

#[test]
fn replies_that_do_not_fit_their_request_are_refused() {
    let mut harness = Harness::ready();
    let page = |entries: Vec<ScratchEntryW>, next| ScratchPage { entries, next };
    let one = || entry("a", ScratchNameW::Exact);
    let read = |offset, stamp| ReadRequest::ReadScratch {
        session: qsession(),
        path: "f".into(),
        offset,
        len: 2,
        stamp,
    };
    let first = answer(&mut harness, read(0, None), chunk(1, 0, b"ab", 4));
    let IntentStatus::Completed(IntentReply::ScratchChunk(ScratchChunkView { stamp, .. })) = first
    else {
        panic!("a part, got {first:?}");
    };
    let endless = Some(WireBytes::new(vec![1]));
    let cases: Vec<(ReadRequest, ServerBody)> = vec![
        (list(None, 1), page(vec![one(), one()], None).into()),
        (list(None, 1), page(Vec::new(), endless).into()),
        (read(0, None), chunk(1, 0, b"abc", 4).into()),
        (read(0, None), chunk(1, 2, b"cd", 4).into()),
        (read(2, Some(stamp)), chunk(2, 2, b"cd", 4).into()),
    ];
    for (n, (request, reply)) in cases.into_iter().enumerate() {
        assert_eq!(
            answer(&mut harness, request, reply),
            IntentStatus::Failed(IntentFailure::MalformedResponse),
            "case {n}"
        );
    }
}

/// How a read ended.
#[derive(Debug)]
enum Ended {
    With(ScratchContents),
    Failed(IntentFailure),
}

impl Ended {
    fn contents(self) -> ScratchContents {
        match self {
            Self::With(contents) => contents,
            Self::Failed(failure) => panic!("contents, got {failure:?}"),
        }
    }

    fn problem(self) -> RpcFailureDetail {
        match self {
            Self::Failed(IntentFailure::Rejected(RpcFailure { detail, .. })) => detail,
            other => panic!("a refusal, got {other:?}"),
        }
    }
}

/// Runs a reader against the replies.
fn run(reader: &mut ScratchFile, replies: impl IntoIterator<Item = ServerBody>) -> Ended {
    let mut harness = Harness::ready();
    let mut step = reader.start();
    let mut replies = replies.into_iter();
    loop {
        let read = match step {
            ScratchFileStep::Done(contents) => return Ended::With(contents),
            ScratchFileStep::Read(read) => read,
        };
        let reply = replies.next().expect("another reply");
        step = match answer(&mut harness, read, reply) {
            IntentStatus::Completed(IntentReply::ScratchChunk(chunk)) => {
                reader.push(chunk).expect("a fitting part")
            }
            IntentStatus::Failed(failure) => match reader.failed(failure) {
                Ok(step) => step,
                Err(failure) => return Ended::Failed(failure),
            },
            other => panic!("a part or a failure, got {other:?}"),
        };
    }
}

/// One part as the client sees it.
fn part(version: u8, offset: u64, data: &[u8], total_size: u64, last: bool) -> ScratchChunkView {
    let first = answer(
        &mut Harness::ready(),
        ReadRequest::ReadScratch {
            session: qsession(),
            path: "f".into(),
            offset: 0,
            len: 4,
            stamp: None,
        },
        chunk(version, 0, b"", 0),
    );
    let IntentStatus::Completed(IntentReply::ScratchChunk(first)) = first else {
        panic!("a part, got {first:?}");
    };
    ScratchChunkView {
        offset,
        total_size,
        data: data.to_vec(),
        last,
        ..first
    }
}

fn reader(max_bytes: u64) -> ScratchFile {
    ScratchFile::new(qsession(), "f".into(), 4, max_bytes).expect("a reader")
}

#[test]
fn a_changed_file_is_read_again_from_its_start_and_never_mixed() {
    let contents = run(
        &mut reader(100),
        [
            chunk(1, 0, b"aaaa", 6).into(),
            changed(),
            chunk(2, 0, b"bbbb", 6).into(),
            chunk(2, 4, b"bb", 6).into(),
        ],
    )
    .contents();
    assert_eq!(
        (contents.data(), contents.is_cut()),
        (&b"bbbbbb"[..], false)
    );
}

#[test]
fn a_file_that_keeps_changing_ends_the_read_after_a_bounded_number_of_starts() {
    let replies = (0..=MAX_SCRATCH_RESTARTS)
        .flat_map(|turn| [chunk(turn as u8, 0, b"aaaa", 6).into(), changed()]);
    let detail = run(&mut reader(100), replies).problem();
    assert_eq!(detail, RpcFailureDetail::Scratch(ScratchProblem::Changed));
}

#[test]
fn a_read_may_stop_early_and_tells_the_whole_size() {
    let text = "aaaaé".as_bytes();
    let contents = run(
        &mut reader(5),
        [
            chunk(1, 0, &text[..4], 100).into(),
            chunk(1, 4, &text[4..5], 100).into(),
        ],
    )
    .contents();
    assert_eq!((contents.total_size(), contents.is_cut()), (100, true));
    assert_eq!(
        contents.text(),
        Some("aaaa"),
        "half a character is left out"
    );
    let empty = run(&mut reader(5), [chunk(1, 0, b"", 0).into()]).contents();
    assert_eq!((empty.text(), empty.is_cut()), (Some(""), false));
    let binary = run(&mut reader(5), [chunk(1, 0, &[0xFF], 1).into()]).contents();
    assert_eq!(binary.text(), None);
}

#[test]
fn a_cut_read_goes_on_from_where_it_stopped() {
    let mut reader = reader(4);
    let start = run(&mut reader, [chunk(1, 0, b"aaaa", 10).into()]).contents();
    assert!(start.is_cut());
    let ScratchFileStep::Read(ReadRequest::ReadScratch {
        offset, len, stamp, ..
    }) = reader.resume(&start, 6)
    else {
        panic!("a read");
    };
    assert_eq!((offset, len, stamp.is_some()), (4, 2, true));
    let more = reader.push(part(1, 4, b"aa", 10, false)).expect("a part");
    let ScratchFileStep::Done(more) = more else {
        panic!("as much as was asked for");
    };
    assert_eq!((more.data(), more.is_cut()), (&b"aaaaaa"[..], true));
    let same = reader.resume(&more, 5);
    assert_eq!(same, ScratchFileStep::Done(more), "nothing to read");
}

#[test]
fn a_part_that_does_not_fit_ends_the_read() {
    let bad = [
        part(2, 4, b"bb", 6, true),
        part(1, 4, b"bb", 7, false),
        part(1, 3, b"abb", 6, true),
        part(1, 4, b"", 6, false),
        part(1, 4, b"bb", 6, false),
        part(1, 4, b"b", 6, true),
        part(1, 4, b"bbb", 6, true),
    ];
    for (n, misfit) in bad.into_iter().enumerate() {
        let mut reader = reader(100);
        reader.start();
        reader
            .push(part(1, 0, b"aaaa", 6, false))
            .expect("the first part");
        let refused = reader.push(misfit).expect_err("a refusal").kind();
        assert_eq!(refused, ErrorKind::Invalid { field: "chunk" }, "part {n}");
    }
    for (chunk_len, max_bytes, field) in [(0, 1, "chunk_len"), (1, 0, "max_bytes")] {
        let refused = ScratchFile::new(qsession(), "f".into(), chunk_len, max_bytes);
        let kind = refused.expect_err("a refusal").kind();
        assert_eq!(kind, ErrorKind::Invalid { field });
    }
}

#[test]
fn each_refused_path_has_its_own_problem() {
    let invalid = |reason| ErrorDetail::InvalidRequest {
        field: "path".into(),
        reason,
    };
    let cases = [
        (
            ErrorDetail::NotFound {
                entity: NotFoundEntity::SCRATCH_PATH,
            },
            ScratchProblem::Missing,
        ),
        (
            invalid(InvalidRequestReason::PATH_NOT_FOLDER),
            ScratchProblem::NotFolder,
        ),
        (
            invalid(InvalidRequestReason::PATH_IS_FOLDER),
            ScratchProblem::IsFolder,
        ),
        (
            invalid(InvalidRequestReason::PATH_NOT_FILE),
            ScratchProblem::NotFile,
        ),
        (
            invalid(InvalidRequestReason::PATH_OUTSIDE),
            ScratchProblem::Outside,
        ),
        (
            invalid(InvalidRequestReason::PATH_NOT_UTF8),
            ScratchProblem::NotUtf8,
        ),
        (
            invalid(InvalidRequestReason::PATH_DENIED),
            ScratchProblem::Denied,
        ),
    ];
    for (detail, problem) in cases {
        let told = run(&mut reader(5), [refusal(&detail)]).problem();
        assert_eq!(told, RpcFailureDetail::Scratch(problem));
    }
}
