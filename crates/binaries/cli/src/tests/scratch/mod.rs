//! `/files` and `/more` step by step, and what a terminal gets of a file.
use crate::prelude::*;

use client_present::ScratchStep;
use client_present::re_exports::UtcOffset;
use client_state::re_exports::{MasterId, SessionId, Timestamp};
use client_state::view::{
    IntentFailure, IntentId, IntentReply, IntentStatus, Q, ReadRequest, RpcCode, RpcFailure,
    RpcFailureDetail, ScratchChunkView, ScratchEntryView, ScratchKind, ScratchName,
    ScratchPageView, ScratchProblem, ScratchStamp,
};

use crate::commands::files::printed;
use crate::tui::commands::{Slash, parse};
use crate::tui::files::{Files, PART};

const READ: IntentId = IntentId::new(1);

fn open(path: &str) -> Files {
    let session = Q::new(
        MasterId::from_bytes([1; 32]),
        SessionId::from_bytes([2; 16]),
    );
    Files::new(session, path, 1 << 15)
}

/// Answers a read of the file `data`.
fn answer(read: &ReadRequest, data: &[u8], version: u8) -> IntentStatus {
    let problem = |problem| {
        IntentStatus::Failed(IntentFailure::Rejected(RpcFailure {
            code: RpcCode::InvalidRequest,
            message: String::new(),
            detail: RpcFailureDetail::Scratch(problem),
            retry_after_ms: None,
        }))
    };
    let ReadRequest::ReadScratch {
        offset, len, stamp, ..
    } = read
    else {
        return problem(ScratchProblem::NotFolder);
    };
    let current = ScratchStamp::from_bytes([version; 32]);
    if stamp.is_some_and(|stamp| stamp != current) {
        return problem(ScratchProblem::Changed);
    }
    let start = usize::try_from(*offset).unwrap();
    let end = data.len().min(start + *len as usize);
    IntentStatus::Completed(IntentReply::ScratchChunk(ScratchChunkView {
        offset: *offset,
        total_size: data.len() as u64,
        stamp: current,
        data: data[start..end].to_vec(),
        last: end == data.len(),
    }))
}

fn printed_lines(files: &mut Files) -> Vec<String> {
    let now = Timestamp::from_unix_millis(60_000).unwrap();
    files.lines(now, UtcOffset::UTC)
}

/// Follows `step` to its end on the file `data` and returns what is printed.
fn run(files: &mut Files, mut step: ScratchStep, data: &[u8], version: u8) -> Vec<String> {
    while let ScratchStep::Read(read) = step {
        files.sent(READ);
        step = files.settle(READ, &answer(&read, data, version)).unwrap();
    }
    assert!(matches!(step, ScratchStep::Done), "{step:?}");
    printed_lines(files)
}

#[test]
fn the_commands_take_a_path_with_spaces() {
    assert_eq!(parse("/files"), Some(Slash::Files(String::new())));
    assert_eq!(parse("/files a b.md "), Some(Slash::Files("a b.md".into())));
    assert_eq!(parse("/more"), Some(Slash::More));
    assert!(matches!(parse("/filesystem"), Some(Slash::Unknown(_))));
}

#[test]
fn a_large_file_is_printed_part_by_part_without_a_gap() {
    let data: String = (0..4_000).map(|n| format!("line {n}\n")).collect();
    let mut files = open("log.txt");
    let start = files.start();
    let lines = run(&mut files, start, data.as_bytes(), 0);
    assert_eq!(lines[0], "log.txt:");
    assert!(
        lines[2].starts_with("Showing the first 16.0 KiB of "),
        "{lines:?}"
    );
    assert!(lines[2].ends_with("Type /more to go on."));
    let mut seen = format!("{}\n", lines[1]);
    assert!(seen.len() as u64 <= PART);
    while let Some(step) = files.more() {
        let lines = run(&mut files, step, data.as_bytes(), 0);
        seen.push_str(&lines[0]);
        seen.push('\n');
    }
    assert_eq!(seen, data);
}

#[test]
fn a_file_that_changed_since_is_printed_from_its_start_again() {
    let mut files = open("log.txt");
    let start = files.start();
    run(&mut files, start, "old\n".repeat(9_000).as_bytes(), 0);
    let step = files.more().unwrap();
    let lines = run(&mut files, step, "new\n".repeat(9_000).as_bytes(), 1);
    assert_eq!(
        lines[0],
        "The file has changed, so it is printed from its start again."
    );
    assert!(lines[2].starts_with("new\nnew"));
}

#[test]
fn a_missed_answer_says_how_to_try_again_and_a_late_one_is_ignored() {
    let mut files = open("log.txt");
    assert!(matches!(files.start(), ScratchStep::Read(_)));
    files.sent(READ);
    assert!(
        files
            .settle(IntentId::new(9), &IntentStatus::Queued)
            .is_none()
    );
    let Some(ScratchStep::Failed(failure)) = files.missed() else {
        panic!("a failure");
    };
    assert!(
        files
            .failure(&failure)
            .ends_with("Type /files log.txt to try again.")
    );
    let late = IntentStatus::Completed(IntentReply::Done);
    assert!(files.settle(READ, &late).is_none());
    assert!(files.missed().is_none());
}

#[test]
fn binary_empty_and_escaped_files_say_what_they_are() {
    let of = |data: &[u8]| {
        let mut files = open("f");
        let start = files.start();
        run(&mut files, start, data, 0)
    };
    assert_eq!(
        of(b"\0\x01\x02")[1],
        "This file is not text. Its size is 3 bytes."
    );
    assert_eq!(of(b"")[1], "This file is empty");
    assert_eq!(of(b"a\x1b[2Jb\r\n")[1], "a\\u{1b}[2Jb");
}

#[test]
fn a_folder_goes_on_with_the_entries_not_printed_yet() {
    let page = |names: &[&str], next| {
        let entries = names.iter().map(|name| ScratchEntryView {
            name: ScratchName::Exact((*name).to_owned()),
            kind: ScratchKind::Folder,
            is_link: false,
            size: 0,
            modified: None,
        });
        IntentStatus::Completed(IntentReply::ScratchPage(ScratchPageView {
            entries: entries.collect(),
            next,
        }))
    };
    let mut files = open("");
    assert!(matches!(files.start(), ScratchStep::Read(_)));
    files.sent(READ);
    let next = client_state::view::ScratchCursor::from_bytes(vec![1]);
    files.settle(READ, &page(&["a"], Some(next))).unwrap();
    assert_eq!(
        printed_lines(&mut files),
        [
            "Scratch files:",
            "a/  folder",
            "Showing the first 1 entry. Type /more to go on."
        ]
    );
    assert!(matches!(files.more(), Some(ScratchStep::Read(_))));
    files.sent(READ);
    files.settle(READ, &page(&["b"], None)).unwrap();
    assert_eq!(printed_lines(&mut files), ["b/  folder"]);
    assert!(files.more().is_none());
}

#[test]
fn a_terminal_gets_escaped_text_and_no_binary() {
    let contents = |data: &[u8]| {
        let mut files = open("f");
        let start = files.start();
        run(&mut files, start, data, 0);
        files.contents().unwrap()
    };
    let text = contents(b"a\x1b]0;x\x07\r\nb");
    assert_eq!(printed(&text, false).unwrap(), b"a\x1b]0;x\x07\r\nb");
    assert_eq!(printed(&text, true).unwrap(), b"a\\u{1b}]0;x\\u{7}\nb\n");
    let error = printed(&contents(b"\0\xff"), true).unwrap_err();
    assert!(error.to_string().contains("Redirect the output to save it"));
}
