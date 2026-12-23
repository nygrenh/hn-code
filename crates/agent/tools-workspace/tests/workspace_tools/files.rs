//! read_file, edit and write: confinement, bounds, matching and diffs.
use std::{fs, time::Duration};

use agent::{FileChange, LineOp, MAX_TOOL_SUMMARY_BYTES, ToolArgs, ToolRegistry, ToolStatus};
use folder::FileLimits;
use runtime_base::CancellationToken;

use crate::fixtures::{Fixture, error_message, pool, symlink};

#[tokio::test]
async fn read_file_returns_the_whole_file_or_a_line_range() {
    let fixture = Fixture::new();
    fixture.write("src/a.txt", "one\ntwo\nthree\n");
    let whole = fixture.call("read_file", r#"{"path":"src/a.txt"}"#).await;
    assert_eq!(whole.status(), &ToolStatus::Ok);
    assert_eq!(
        whole.summary(),
        "src/a.txt: bytes 0-14 of 14\none\ntwo\nthree\n"
    );
    let range = fixture
        .call(
            "read_file",
            r#"{"path":"./src/a.txt","range":{"start":2,"end":2}}"#,
        )
        .await;
    assert_eq!(range.summary(), "src/a.txt: lines 2-2\ntwo\n");
    assert!(!range.truncated());
}

#[tokio::test]
async fn read_file_range_outside_the_file_is_an_error_outcome() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "one\n");
    for range in [r#"{"start":5}"#, r#"{"start":0}"#, r#"{"start":1,"end":0}"#] {
        let args = format!(r#"{{"path":"a.txt","range":{range}}}"#);
        let outcome = fixture.call("read_file", &args).await;
        assert!(error_message(&outcome).contains("range"), "{range}");
    }
}

#[tokio::test]
async fn path_escapes_are_error_outcomes_for_every_file_tool() {
    let fixture = Fixture::new();
    symlink(
        &fixture.outside().join("secret"),
        &fixture.root().join("link"),
    );
    symlink(&fixture.outside(), &fixture.root().join("dir"));
    for path in [
        "../outside/secret",
        "/etc/passwd",
        ".git/config",
        "link",
        "dir/secret",
    ] {
        let calls = [
            ("read_file", format!(r#"{{"path":"{path}"}}"#)),
            (
                "edit",
                format!(r#"{{"path":"{path}","old":"needle","new":"x"}}"#),
            ),
            ("write", format!(r#"{{"path":"{path}","content":"x"}}"#)),
        ];
        for (tool, args) in calls {
            let outcome = fixture.call(tool, &args).await;
            assert!(
                matches!(outcome.status(), ToolStatus::Error { .. }),
                "{tool} {path}: {:?}",
                outcome.status()
            );
            assert!(outcome.diff().is_none());
        }
    }
    assert_eq!(
        fs::read_to_string(fixture.outside().join("secret")).expect("secret"),
        "needle secret\n"
    );
    assert!(!fixture.root().join("etc").exists());
}

#[tokio::test]
async fn malformed_arguments_are_error_outcomes() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "x\n");
    let calls = [
        ("read_file", "not json"),
        ("read_file", r#"{"path":"a.txt","extra":1}"#),
        ("read_file", r#"{"path":7}"#),
        (
            "read_file",
            r#"{"path":"a.txt","range":{"start":1,"stop":2}}"#,
        ),
        ("read_file", "{}"),
        ("search", r#"{"pattern":"x","literal":"yes"}"#),
        ("search", r#"{"pattern":"x","include_ignored":1}"#),
        ("find_files", r#"{"pattern":7}"#),
        ("edit", r#"{"path":"a.txt","old":"x"}"#),
        ("edit", r#"{"path":"a.txt","old":"","new":"y"}"#),
        ("edit", r#"{"path":"a.txt","old":"x","new":"x"}"#),
        ("write", r#"{"path":"a.txt","contents":"y"}"#),
        ("run_command", r#"{"command":"true","timeout":0}"#),
        ("run_command", r#"{"command":"true","cwd":"/"}"#),
        ("run_command", r#"{"command":"true","cwd":null,"dir":"a"}"#),
        ("run_command", r#"{"command":"   "}"#),
    ];
    for (tool, args) in calls {
        let outcome = fixture.call(tool, args).await;
        assert!(
            matches!(outcome.status(), ToolStatus::Error { .. }),
            "{tool} {args}: {:?}",
            outcome.status()
        );
    }
    assert_eq!(fixture.read("a.txt"), "x\n");
}

#[tokio::test]
async fn read_file_of_a_large_file_bounds_the_summary_and_stores_a_blob() {
    let fixture = Fixture::new();
    let contents = "0123456789\n".repeat(2000);
    fixture.write("big.txt", &contents);
    let outcome = fixture.call("read_file", r#"{"path":"big.txt"}"#).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok);
    assert!(outcome.summary().len() <= MAX_TOOL_SUMMARY_BYTES);
    assert!(outcome.truncated());
    let blob = outcome.output().expect("blob");
    assert_eq!(blob.size(), contents.len() as u64);
    assert_eq!(blob.media_type(), "text/plain");
    assert_eq!(fixture.blobs.stored.lock().unwrap()[0], contents.as_bytes());
}

#[tokio::test]
async fn read_file_above_the_read_limit_reads_only_the_bound() {
    let fixture = Fixture::with_limits(FileLimits::new(8, 8).expect("limits"));
    fixture.write("a.txt", "abc\ndefghijkl\n");
    let outcome = fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok);
    assert!(
        outcome
            .summary()
            .contains("truncated, continue with offset 8")
    );
    assert!(outcome.summary().ends_with("abc\ndefg"));
}

#[tokio::test]
async fn read_file_refuses_binary_and_missing_files() {
    let fixture = Fixture::new();
    fixture.write("bin", [0_u8, 1, 2]);
    let binary = fixture.call("read_file", r#"{"path":"bin"}"#).await;
    assert!(error_message(&binary).contains("binary"));
    let missing = fixture.call("read_file", r#"{"path":"nope"}"#).await;
    assert!(matches!(missing.status(), ToolStatus::Error { .. }));
}

#[tokio::test]
async fn edit_replaces_a_unique_match_and_reports_the_diff() {
    let fixture = Fixture::new();
    fixture.write("src/lib.rs", "fn a() {}\nfn b() {}\nfn c() {}\n");
    let outcome = fixture
        .call(
            "edit",
            r#"{"path":"src/lib.rs","old":"fn b() {}","new":"fn b() { 1 }"}"#,
        )
        .await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        fixture.read("src/lib.rs"),
        "fn a() {}\nfn b() { 1 }\nfn c() {}\n"
    );
    let (diff, summary) = outcome.diff().expect("diff");
    let file = &diff.files[0];
    assert_eq!(file.path, "src/lib.rs");
    assert_eq!(file.change, FileChange::Modified);
    let changed: Vec<(LineOp, &str)> = file.hunks[0]
        .lines
        .iter()
        .filter(|line| line.op != LineOp::Context)
        .map(|line| (line.op, line.text.as_str()))
        .collect();
    assert_eq!(
        changed,
        [
            (LineOp::Delete, "fn b() {}"),
            (LineOp::Insert, "fn b() { 1 }")
        ]
    );
    assert_eq!((summary.insertions, summary.deletions), (1, 1));
    assert_eq!(outcome.summary(), "edited src/lib.rs: +1 -1 lines");
}

#[tokio::test]
async fn edit_without_a_unique_match_changes_nothing() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "same\nsame\nother\naaa\n");
    let none = fixture
        .call("edit", r#"{"path":"a.txt","old":"missing","new":"x"}"#)
        .await;
    assert!(error_message(&none).contains("not found"));
    let ambiguous = fixture
        .call("edit", r#"{"path":"a.txt","old":"same","new":"x"}"#)
        .await;
    assert!(error_message(&ambiguous).contains("more than once"));
    let overlapping = fixture
        .call("edit", r#"{"path":"a.txt","old":"aa","new":"b"}"#)
        .await;
    assert!(error_message(&overlapping).contains("more than once"));
    assert_eq!(fixture.read("a.txt"), "same\nsame\nother\naaa\n");
}

/// The closest place is only shown: even one clear near match is never edited.
#[tokio::test]
async fn edit_shows_the_closest_place_and_leaves_the_file_alone() {
    let fixture = Fixture::new();
    fixture.write("src/a.rs", "fn a() {\n\tcall();\n}\n");
    let outcome = fixture
        .call(
            "edit",
            r#"{"path":"./src/a.rs","old":"fn a() {\n    call();\n}","new":"x"}"#,
        )
        .await;
    assert_eq!(
        error_message(&outcome),
        "old text was not found; src/a.rs has it at line 1 with different whitespace\n\
         first difference: the file has 1 newline, 1 tab where old has 1 newline, 4 spaces\n    \
             1 | fn a() {\n    \
             2 | \tcall();\n    \
             3 | }"
    );
    assert_eq!(fixture.read("src/a.rs"), "fn a() {\n\tcall();\n}\n");
    let far = r#"{"path":"src/a.rs","old":"struct Point { x: i32 }","new":"x"}"#;
    let far = fixture.call("edit", far).await;
    assert_eq!(error_message(&far), "old text was not found");
}

#[tokio::test]
async fn edit_refuses_a_file_over_the_read_limit() {
    let fixture = Fixture::with_limits(FileLimits::new(4, 64).expect("limits"));
    fixture.write("a.txt", "0123456789");
    let outcome = fixture
        .call("edit", r#"{"path":"a.txt","old":"0","new":"x"}"#)
        .await;
    assert!(error_message(&outcome).contains("read limit"));
    assert_eq!(fixture.read("a.txt"), "0123456789");
}

#[tokio::test]
async fn write_creates_and_replaces_files_with_diffs() {
    let fixture = Fixture::new();
    let created = fixture
        .call(
            "write",
            r#"{"path":"new/dir/a.txt","content":"one\ntwo\n"}"#,
        )
        .await;
    assert_eq!(created.status(), &ToolStatus::Ok);
    assert_eq!(fixture.read("new/dir/a.txt"), "one\ntwo\n");
    let (diff, summary) = created.diff().expect("diff");
    assert_eq!(diff.files[0].change, FileChange::Added);
    assert_eq!((summary.insertions, summary.deletions), (2, 0));
    let replaced = fixture
        .call("write", r#"{"path":"new/dir/a.txt","content":"one\n"}"#)
        .await;
    let (diff, summary) = replaced.diff().expect("diff");
    assert_eq!(diff.files[0].change, FileChange::Modified);
    assert_eq!((summary.insertions, summary.deletions), (0, 1));
    assert_eq!(fixture.read("new/dir/a.txt"), "one\n");
}

#[tokio::test]
async fn write_over_the_write_limit_or_onto_a_directory_is_an_error_outcome() {
    let fixture = Fixture::with_limits(FileLimits::new(64, 4).expect("limits"));
    let large = fixture
        .call("write", r#"{"path":"a.txt","content":"too long"}"#)
        .await;
    assert!(matches!(large.status(), ToolStatus::Error { .. }));
    assert!(!fixture.root().join("a.txt").exists());
    fs::create_dir_all(fixture.root().join("dir")).expect("dir");
    let directory = fixture
        .call("write", r#"{"path":"dir","content":""}"#)
        .await;
    assert!(matches!(directory.status(), ToolStatus::Error { .. }));
}

#[tokio::test]
async fn file_tools_run_on_the_blocking_pool_and_report_a_full_pool() {
    let mut fixture = Fixture::new();
    fixture.write("a.txt", "x\n");
    fixture.pool = pool(1, 0);
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let pool = fixture.pool.clone();
    let occupied = tokio::spawn(async move {
        pool.run("occupy", move || gate.recv_timeout(Duration::from_secs(10)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let outcome = fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
    assert!(error_message(&outcome).contains("busy"));
    release.send(()).expect("release");
    occupied
        .await
        .expect("join")
        .expect("occupy")
        .expect("gate");
    let after = fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
    assert_eq!(after.status(), &ToolStatus::Ok);
}

#[tokio::test]
async fn cancelled_or_expired_file_calls_end_without_running() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "x\n");
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = fixture
        .call_with(
            "write",
            r#"{"path":"a.txt","content":"y"}"#,
            token,
            Duration::from_secs(10),
        )
        .await;
    assert_eq!(cancelled.status(), &ToolStatus::Cancelled);
    let expired = fixture
        .call_with(
            "read_file",
            r#"{"path":"a.txt"}"#,
            CancellationToken::new(),
            Duration::ZERO,
        )
        .await;
    assert_eq!(expired.status(), &ToolStatus::TimedOut);
    assert_eq!(fixture.read("a.txt"), "x\n");
}

#[test]
fn tool_args_reject_oversized_text_before_any_tool_sees_it() {
    let huge = "x".repeat(agent::MAX_TOOL_ARGS_BYTES + 1);
    let error = ToolArgs::try_new(huge).unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::InvalidRequest);
    let registry = hn_code_tools_workspace::WorkspaceTools::try_new().expect("registry");
    assert!(registry.get("read_file").is_some());
}
