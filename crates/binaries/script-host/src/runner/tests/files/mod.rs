//! A master that answers file requests wrongly, late or not at all.
use crate::prelude::*;

use frame_protocol::{
    FileAccess, FileData, FileFailure, FileFailureKind, FilePath, FileRequest, FileValue,
    FilesStart, Message, Phase, TerminalStatus, Value,
};

use super::{input, served};

fn folders() -> FilesStart {
    let path = |path| FilePath::try_new(path).expect("path");
    FilesStart {
        project_root: path("/work"),
        scratch_root: path("/scratch"),
        access: FileAccess::ReadWrite,
    }
}

fn result(request_id: u64, value: FileValue) -> (Phase, Message) {
    let result = Ok(value);
    (
        Phase::Suspension,
        Message::FileResult { request_id, result },
    )
}

const RESUME: (Phase, Message) = (Phase::Suspension, Message::Resume);

fn run(source: &str, responses: Vec<(Phase, Message)>) -> (Result<(), Error>, Vec<Message>) {
    served(input(source, Some(folders()), responses))
}

fn text(text: &str) -> FileValue {
    FileValue::Content(FileData::Text(text.to_owned()))
}

/// State and file requests share one row of numbers, and a request names its place.
#[test]
fn requests_are_numbered_and_located() {
    let state = Message::StateResult {
        request_id: 1,
        result: Ok(Value::None),
    };
    let source = "load('k')\nfrom pathlib import Path\nPath('a/../b').read_text()";
    let responses = vec![
        (Phase::Suspension, state),
        RESUME,
        result(2, text("content")),
        RESUME,
    ];
    let (ending, messages) = run(source, responses);
    ending.expect("serve");
    let (range, path) = messages
        .iter()
        .find_map(|message| match message {
            Message::File {
                request_id: 2,
                range,
                request: FileRequest::Read { path, .. },
            } => Some((range, path.as_str())),
            _ => None,
        })
        .expect("a read");
    assert!(path.starts_with("/work/"), "{path}");
    let place = range.start as usize..range.end as usize;
    assert_eq!(source.get(place), Some("Path('a/../b').read_text()"));
    assert!(matches!(
        messages.last(),
        Some(Message::Terminal {
            status: TerminalStatus::Ok,
            ..
        })
    ));
}

#[test]
fn an_answer_that_does_not_fit_ends_the_helper() {
    let read = "open('a').read()";
    for (source, responses) in [
        // Another request's number.
        (read, vec![result(9, FileValue::Done)]),
        // Opening gives no content.
        (read, vec![result(1, text("x")), RESUME]),
        // A walk gives a tree.
        (
            "import os\nlist(os.walk('.'))",
            vec![result(1, FileValue::Names(Vec::new())), RESUME],
        ),
        // The script is not resumed.
        (
            read,
            vec![result(1, FileValue::Done), result(1, FileValue::Done)],
        ),
    ] {
        let (ending, messages) = run(source, responses);
        let error = ending.expect_err("a broken conversation");
        assert_eq!(error.kind(), ErrorKind::Protocol, "{source}");
        assert!(
            !messages
                .iter()
                .any(|message| matches!(message, Message::Terminal { .. }))
        );
    }
}

/// A script cannot swallow a master that goes away or aborts while a file is asked for.
#[test]
fn an_abort_ends_a_waiting_file_request() {
    let source = "try:\n    open('a')\nexcept BaseException:\n    print('caught')";
    let abort = Message::Abort {
        reason: frame_protocol::AbortReason::Cancelled,
    };
    let (ending, messages) = run(source, vec![(Phase::Suspension, abort)]);
    assert_eq!(ending.expect_err("an abort").kind(), ErrorKind::Aborted);
    assert_eq!(messages.last(), Some(&Message::AbortAck));
}

#[test]
fn a_failure_is_an_exception_the_script_may_catch() {
    let source = "try:\n    open('a')\nexcept FileNotFoundError as error:\n    print(error)";
    let failure = FileFailure {
        kind: FileFailureKind::NotFound,
        text: "gone".to_owned(),
    };
    let answer = Message::FileResult {
        request_id: 1,
        result: Err(failure),
    };
    let (ending, messages) = run(source, vec![(Phase::Suspension, answer), RESUME]);
    ending.expect("serve");
    assert!(
        messages
            .iter()
            .any(|message| matches!(message, Message::Print { bytes, .. } if bytes == b"gone\n"))
    );
}
