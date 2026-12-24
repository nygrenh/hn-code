//! What is said about scratch files, which paths a plan names, and browsing step by step.
use crate::prelude::*;

use client_state::re_exports::{MasterId, SessionId};
use client_state::view::{
    Effects, IntentFailure, IntentReply, IntentStatus, Q, ReadRequest, RpcCode, RpcFailure,
    RpcFailureDetail, ScratchEntryView, ScratchKind, ScratchName, ScratchPageView, ScratchProblem,
    ToolCallState, ToolResultView, ToolStatus, TranscriptEntry,
};
use time_base::Timestamp;

use crate::{
    ScratchOpen, ScratchShown, ScratchStep, scratch_closed, scratch_facts, scratch_failure,
    scratch_name, scratch_paths, scripts_ended, visible_text,
};

fn session() -> Q<SessionId> {
    Q::new(
        MasterId::from_bytes([1; 32]),
        SessionId::from_bytes([2; 16]),
    )
}

fn entry(name: ScratchName, kind: ScratchKind) -> ScratchEntryView {
    ScratchEntryView {
        name,
        kind,
        is_link: false,
        size: 1_536,
        modified: Timestamp::from_unix_millis(0).ok(),
    }
}

fn refusal(problem: ScratchProblem) -> IntentFailure {
    IntentFailure::Rejected(RpcFailure {
        code: RpcCode::InvalidRequest,
        message: String::new(),
        detail: RpcFailureDetail::Scratch(problem),
        retry_after_ms: None,
    })
}

#[test]
fn hidden_characters_are_written_out() {
    let name = ScratchName::Exact(String::from("a\u{1b}[31m\n\u{202e}b\t.md"));
    assert_eq!(scratch_name(&name), "a\\u{1b}[31m\\n\\u{202e}b\\t.md");
    assert_eq!(visible_text("a\tb\n\u{7}\r"), "a\tb\n\\u{7}\\r");
    assert_eq!(visible_text("žluťoučký 🐎"), "žluťoučký 🐎");
}

#[test]
fn entries_say_what_they_are_and_why_they_stay_closed() {
    let now = Timestamp::from_unix_millis(180_000).expect("a time");
    let exact = || ScratchName::Exact(String::from("x"));
    let facts =
        |entry: &ScratchEntryView| scratch_facts(entry, |at| crate::when(now, at, UtcOffset::UTC));
    let file = entry(exact(), ScratchKind::File);
    assert_eq!(facts(&file), "1.5 KiB, 3 minutes ago");
    let linked = ScratchEntryView {
        is_link: true,
        modified: None,
        ..entry(exact(), ScratchKind::Folder)
    };
    assert_eq!(facts(&linked), "link, folder");
    assert_eq!(scratch_closed(&file), None);
    assert_eq!(scratch_closed(&linked), None);
    let closed = [
        entry(exact(), ScratchKind::Link),
        entry(exact(), ScratchKind::Other),
        entry(ScratchName::Unusable(String::from("x")), ScratchKind::File),
    ];
    assert!(closed.iter().all(|entry| scratch_closed(entry).is_some()));
}

const ROOT: &str = "/home/me/my data/sessions/7/scratch";

#[test]
fn only_paths_below_the_scratch_variable_count_while_the_folder_is_unknown() {
    let text = "Read $HN_CODE_SCRATCH/notes/a b.md, then ${HN_CODE_SCRATCH}/data.csv. \
        Again $HN_CODE_SCRATCH/data.csv, never $HN_CODE_SCRATCH/../x, $HN_CODE_SCRATCH/, \
        /tmp/scratch/x.md, SCRATCH/x.md or $HN_CODE_SCRATCH_2/y.";
    assert_eq!(scratch_paths(text, None), ["notes/a", "data.csv"]);
    assert!(scratch_paths(&format!("{ROOT}/a.md"), None).is_empty());
    for nowhere in ["", "/"] {
        assert!(scratch_paths("/etc/passwd", Some(nowhere)).is_empty());
    }
    let many: String = (0..20).map(|n| format!("$HN_CODE_SCRATCH/{n} ")).collect();
    assert_eq!(scratch_paths(&many, None).len(), 5);
}

#[test]
fn the_folder_s_own_path_counts_only_as_a_whole() {
    let found = |text: &str| scratch_paths(&text.replace("ROOT", ROOT), Some(ROOT));
    for (text, path) in [
        ("ROOT/notes/plan.md", "notes/plan.md"),
        ("See ROOT/notes/plan.md.", "notes/plan.md"),
        ("[plan](ROOT/plan.md), and more", "plan.md"),
        ("**ROOT/plan.md**", "plan.md"),
        ("--out=ROOT/plan.md", "plan.md"),
        ("ROOT/dir/", "dir"),
    ] {
        assert_eq!(found(text), [path], "{text}");
    }
    for text in [
        "ROOT",
        "ROOT/",
        "ROOT-old/plan.md",
        "ROOTS/plan.md",
        "/backupROOT/plan.md",
        "/backup/ROOT/plan.md",
        "~ROOT/plan.md",
        "host:ROOT/plan.md",
        "${BACKUP}ROOT/plan.md",
        "ROOT/../../8/scratch/plan.md",
        "ROOT\\plan.md",
    ] {
        assert!(found(text).is_empty(), "{text}");
    }
    let closed = format!("{ROOT}/");
    assert_eq!(
        scratch_paths(&format!("{ROOT}/a.md"), Some(&closed)),
        ["a.md"]
    );
}

#[test]
fn one_file_in_several_forms_counts_once_and_in_order() {
    let text =
        format!("`{ROOT}/b.md`, $HN_CODE_SCRATCH/a.md, ${{HN_CODE_SCRATCH}}/b.md and {ROOT}/a.md");
    assert_eq!(scratch_paths(&text, Some(ROOT)), ["b.md", "a.md"]);
}

#[test]
fn only_a_path_that_fills_its_backticks_may_hold_spaces() {
    let found = |text: &str| scratch_paths(&text.replace("ROOT", ROOT), Some(ROOT));
    for (text, path) in [
        ("`ROOT/my notes/a b.md` and c", "my notes/a b.md"),
        ("`$HN_CODE_SCRATCH/a b.md`", "a b.md"),
        ("`` ROOT/a `b.md ``", "a `b.md"),
        ("ROOT/a b.md", "a"),
        ("`cat ROOT/a b.md`", "a"),
        // The first backtick closes, or nothing does.
        ("`x`ROOT/a b` c", "a"),
        ("`ROOT/a b.md", "a"),
        ("`ROOT/a b.md\nnext`", "a"),
        ("```\nROOT/a b.md\n```", "a"),
    ] {
        assert_eq!(found(text), [path], "{text}");
    }
}

#[test]
fn a_windows_folder_is_found_with_both_separators() {
    let root = r"C:\Users\me\scratch";
    let text = r"C:\Users\me\scratch\notes\a.md, C:/Users/me/scratch/b.md, `C:\Users\me/scratch\c d.md`,
        $HN_CODE_SCRATCH\notes\a.md, C:\Users\me\scratch-old\x.md and D:\C:\Users\me\scratch\y.md";
    assert_eq!(
        scratch_paths(text, Some(root)),
        ["notes/a.md", "b.md", "c d.md"]
    );
    let share = r"\\server\data\scratch";
    assert_eq!(
        scratch_paths(r"\\server\data\scratch\a.md", Some(share)),
        ["a.md"]
    );
}

#[test]
fn a_missing_folder_is_not_called_a_file() {
    let said = |folder| scratch_failure(&refusal(ScratchProblem::Missing), folder, None).headline;
    assert_eq!(said(true), "The folder no longer exists");
    assert_eq!(said(false), "The file no longer exists");
    let changed = scratch_failure(&refusal(ScratchProblem::Changed), false, None);
    assert_eq!(changed.headline, "The file keeps changing");
    assert!(changed.detail.is_some());
    for lost in [IntentFailure::NotConnected, IntentFailure::ConnectionLost] {
        let detail = scratch_failure(&lost, true, None).detail.expect("advice");
        assert!(!detail.contains("changes"), "a read changes nothing");
    }
}

#[test]
fn only_a_script_that_ends_changes_the_mark() {
    let with = |tool: &str, ended: bool| {
        let mut call = crate::chat::tests::call(tool, "{}");
        if ended {
            call.state = ended_state();
        }
        let mut turn = super::plan::turn(1, None);
        turn.entries = vec![TranscriptEntry::Tool(Box::new(call))];
        scripts_ended(&super::plan::view(vec![turn], Vec::new()))
    };
    let running = with("run_script", false);
    assert!(running.is_some());
    assert_ne!(with("run_script", true), running);
    assert_eq!(with("read_file", true), running);
}

fn ended_state() -> ToolCallState {
    ToolCallState::Completed(Box::new(ToolResultView {
        status: ToolStatus::Ok,
        exit_code: Some(0),
        summary: String::new(),
        output: None,
        output_preview: String::new(),
        truncated: false,
        diff: None,
        duration_ms: None,
        partial_effects: Effects::None,
        at: Timestamp::from_unix_millis(0).expect("a time"),
        child_digest: None,
        capture: None,
        store_manifest: None,
    }))
}

#[test]
fn a_path_of_the_other_kind_is_read_as_what_it_is_once() {
    let mut open = ScratchOpen::new(session(), "x".into(), ScratchKind::File, 4, 8);
    let ScratchStep::Read(ReadRequest::ReadScratch { .. }) = open.start() else {
        panic!("a file first");
    };
    let ScratchStep::Read(ReadRequest::ListScratch { .. }) =
        open.failed(refusal(ScratchProblem::IsFolder))
    else {
        panic!("then a folder");
    };
    assert!(open.is_folder());
    let step = open.failed(refusal(ScratchProblem::NotFolder));
    assert!(matches!(step, ScratchStep::Failed(_)), "no third guess");
    assert!(!open.is_reading());
}

#[test]
fn a_failed_page_leaves_the_earlier_ones_and_an_odd_answer_fails() {
    let page = |next| {
        IntentStatus::Completed(IntentReply::ScratchPage(ScratchPageView {
            entries: vec![entry(ScratchName::Exact("a".into()), ScratchKind::File)],
            next,
        }))
    };
    let mut open = ScratchOpen::new(session(), String::new(), ScratchKind::File, 4, 8);
    assert!(matches!(open.start(), ScratchStep::Read(_)));
    assert!(open.settle(&IntentStatus::Queued).is_none());
    assert!(matches!(open.settle(&page(None)), Some(ScratchStep::Done)));
    assert!(matches!(open.start(), ScratchStep::Read(_)));
    let odd = open.settle(&IntentStatus::Completed(IntentReply::Done));
    assert!(matches!(
        odd,
        Some(ScratchStep::Failed(IntentFailure::MalformedResponse))
    ));
    let Some(ScratchShown::Folder(folder)) = open.shown() else {
        panic!("the folder stays");
    };
    assert_eq!(folder.entries().len(), 1);
}
