//! Each tool's typed result: declared shape, field values and why data is missing.
use std::sync::atomic::Ordering;

use agent::{MAX_RESULT_LIST_ITEMS, ResultBody, ToolOutcome, ToolRegistry, ToolStatus, Truncation};
use serde_json::{Value, json};

use crate::fixtures::{Fixture, error_message};

fn body(outcome: &ToolOutcome) -> String {
    match outcome.result().expect("typed result").body() {
        Some(ResultBody::Text(text)) => text.clone(),
        other => panic!("expected inline text, got {other:?}"),
    }
}

fn len(list: &Value) -> usize {
    list.as_array().expect("list").len()
}

/// The sum of the `count` fields of a search.
fn counted(shape: &Value) -> i64 {
    let counts = shape["counts"].as_array().expect("counts");
    counts
        .iter()
        .map(|row| row["count"].as_i64().expect("count"))
        .sum()
}

#[test]
fn every_tool_declares_a_signature() {
    let fixture = Fixture::new();
    for descriptor in fixture.registry.descriptors() {
        let signature = descriptor.signature().expect("declared signature");
        assert!(!signature.input().is_empty());
        assert!(!signature.output().is_empty());
    }
}

#[test]
fn descriptions_teach_checking_truncation() {
    let fixture = Fixture::new();
    for name in ["read_file", "search", "find_files"] {
        let tool = fixture.registry.get(name).expect("tool");
        let description = tool.descriptor().description();
        assert!(description.contains("truncated"), "{name}");
    }
}

/// Optional arguments that are rarely right say so, so models do not fill them in.
#[test]
fn rare_arguments_say_when_to_leave_them_out() {
    let fixture = Fixture::new();
    for (name, argument) in [
        ("search", "path"),
        ("search", "max_matches"),
        ("search", "count_only"),
        ("find_files", "path"),
        ("run_command", "cwd"),
    ] {
        let tool = fixture.registry.get(name).expect("tool");
        let schema: Value = serde_json::from_str(tool.descriptor().input_schema()).expect("schema");
        let text = schema["properties"][argument]["description"]
            .as_str()
            .expect("text");
        assert!(
            text.starts_with("Only to ") || text.starts_with("Normally left out"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn read_file_reports_lines_size_and_where_to_go_on() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "one\ntwo\nthree");
    fixture.write("empty", "");
    let shape = |first: Option<u64>, total: Option<u64>, next: Option<u64>| {
        json!({"truncated": false, "reason": null, "path": "a.txt", "first_line": first,
               "total_lines": total, "size": 13, "next_offset": next})
    };
    for (args, expected) in [
        (r#"{"path":"./a.txt"}"#, shape(Some(1), Some(3), None)),
        (
            r#"{"path":"a.txt","offset":1,"limit":3}"#,
            shape(None, None, Some(4)),
        ),
        (
            r#"{"path":"a.txt","limit":4}"#,
            shape(Some(1), None, Some(4)),
        ),
        (
            r#"{"path":"a.txt","range":{"start":2}}"#,
            shape(Some(2), Some(3), None),
        ),
        (
            r#"{"path":"a.txt","range":{"start":2,"end":2}}"#,
            shape(Some(2), None, Some(8)),
        ),
    ] {
        assert_eq!(fixture.data("read_file", args).await, expected, "{args}");
    }
    let empty = fixture.data("read_file", r#"{"path":"empty"}"#).await;
    assert_eq!(
        (&empty["total_lines"], &empty["size"]),
        (&json!(0), &json!(0))
    );
}

#[tokio::test]
async fn search_returns_matches_counts_and_a_total() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "needle\nhay\n needle needle\n");
    fixture.write("d/b.txt", "needle\n");
    fixture.write("bin", [0_u8, 1]);
    let shape = fixture.data("search", r#"{"pattern":"needle"}"#).await;
    let row = |path: &str, line: u64, text: &str| json!({"path": path, "line": line, "text": text});
    let counts = json!([{"path": "a.txt", "count": 2}, {"path": "d/b.txt", "count": 1}]);
    assert_eq!(
        shape,
        json!({
            "truncated": false,
            "reason": null,
            "matches": [row("a.txt", 1, "needle"), row("a.txt", 3, " needle needle"), row("d/b.txt", 1, "needle")],
            "total": 3,
            "counts": counts,
            "skipped": 1,
            "cut_lines": 0,
        })
    );
    let only = fixture
        .data("search", r#"{"pattern":"needle","count_only":true}"#)
        .await;
    assert_eq!((&only["counts"], &only["total"]), (&counts, &json!(3)));
    assert_eq!(only["matches"], json!([]));
    let folder = fixture
        .data("search", r#"{"pattern":"needle","path":"d"}"#)
        .await;
    assert_eq!(folder["matches"], json!([row("d/b.txt", 1, "needle")]));
    let none = fixture.data("search", r#"{"pattern":"absent"}"#).await;
    assert_eq!(
        (&none["matches"], &none["counts"]),
        (&json!([]), &json!([]))
    );
    assert_eq!(
        (&none["total"], &none["truncated"]),
        (&json!(0), &json!(false))
    );
    let missing = fixture
        .call("search", r#"{"pattern":"x","path":"nope"}"#)
        .await;
    assert!(error_message(&missing).contains("does not exist"));
}

#[tokio::test]
async fn a_match_limit_leaves_the_total_open_and_says_what_helps() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "needle\n".repeat(150));
    fixture.write("b.txt", "needle\n".repeat(500));
    let cut = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    let shape = fixture.shape("search", &cut);
    assert_eq!(
        (&shape["truncated"], &shape["reason"]),
        (&json!(true), &json!("match_limit"))
    );
    assert_eq!((len(&shape["matches"]), counted(&shape)), (200, 200));
    assert_eq!(shape["total"], Value::Null);
    assert!(
        cut.summary().contains("; to continue, raise max_matches"),
        "{}",
        cut.summary()
    );
    // Exactly at the limit nothing is missing.
    let exact = fixture
        .data("search", r#"{"pattern":"needle","max_matches":650}"#)
        .await;
    assert_eq!(
        (&exact["truncated"], &exact["total"]),
        (&json!(false), &json!(650))
    );
}

#[tokio::test]
async fn the_largest_list_of_matches_is_whole_and_one_more_is_cut() {
    let fixture = Fixture::new();
    for (lines, truncated) in [
        (MAX_RESULT_LIST_ITEMS, false),
        (MAX_RESULT_LIST_ITEMS + 1, true),
    ] {
        fixture.write("a.txt", "needle\n".repeat(lines));
        let outcome = fixture
            .call("search", r#"{"pattern":"needle","max_matches":5000}"#)
            .await;
        let shape = fixture.shape("search", &outcome);
        assert_eq!(len(&shape["matches"]), MAX_RESULT_LIST_ITEMS);
        assert_eq!(shape["truncated"], truncated);
        // The limit cannot be raised further.
        assert!(!outcome.summary().contains("raise max_matches"));
    }
}

#[tokio::test]
async fn long_lines_are_cut_visibly_and_large_results_stop_at_the_size_limit() {
    let fixture = Fixture::new();
    fixture.write("a.txt", format!("needle {}\nneedle\n", "é".repeat(600)));
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    let shape = fixture.shape("search", &outcome);
    assert_eq!(
        (&shape["cut_lines"], &shape["reason"]),
        (&json!(1), &json!("line_limit"))
    );
    // The match itself is not missing.
    assert_eq!(
        (&shape["truncated"], &shape["total"]),
        (&json!(false), &json!(2))
    );
    let text = shape["matches"][0]["text"].as_str().expect("text");
    assert!((990..=1000).contains(&text.len()), "{}", text.len());
    assert!(outcome.summary().lines().all(|line| line.len() < 260));

    fixture.write("a.txt", format!("needle {}\n", "x".repeat(900)).repeat(800));
    let outcome = fixture
        .call("search", r#"{"pattern":"needle","max_matches":5000}"#)
        .await;
    let shape = fixture.shape("search", &outcome);
    assert_eq!(
        (&shape["truncated"], &shape["reason"]),
        (&json!(true), &json!("size_limit"))
    );
    assert_eq!(shape["total"], Value::Null);
    let kept = len(&shape["matches"]);
    assert!((400..600).contains(&kept), "{kept}");
    assert_eq!(counted(&shape), kept as i64);
    assert!(
        outcome.summary().contains("size limit"),
        "{}",
        outcome.summary()
    );
}

/// Counts of more files than a list holds keep an exact total and say that files are missing.
#[tokio::test]
async fn counts_past_the_list_limit_are_cut_but_the_total_is_exact() {
    let fixture = Fixture::new();
    for index in 0..MAX_RESULT_LIST_ITEMS + 10 {
        fixture.write(&format!("f{index}"), "x\nx\n");
        fixture.write(&format!("one/f{index}"), "y\n");
    }
    let shape = fixture
        .data("search", r#"{"pattern":"x","count_only":true}"#)
        .await;
    assert_eq!(len(&shape["counts"]), MAX_RESULT_LIST_ITEMS);
    assert_eq!(
        (&shape["truncated"], &shape["reason"]),
        (&json!(true), &json!("file_limit"))
    );
    assert_eq!(shape["total"], json!(2 * (MAX_RESULT_LIST_ITEMS + 10)));
    // Returning lines, the match limit is reached first and named.
    let args = r#"{"pattern":"y","path":"one","max_matches":5000}"#;
    let shape = fixture.data("search", args).await;
    assert_eq!(shape["reason"], "match_limit");
    assert_eq!(counted(&shape), 5000);
}

#[tokio::test]
async fn at_the_walk_limit_only_a_start_folder_helps() {
    let fixture = Fixture::new();
    for index in 0..20_100 {
        fixture.write(&format!("d{}/f{index}.txt", index % 50), "x\n");
    }
    fixture.write("zzz/late.txt", "needle\n");
    for (name, args) in [
        ("search", r#"{"pattern":"needle","path_glob":"zzz/*"}"#),
        ("search", r#"{"pattern":"x","count_only":true}"#),
        ("search", r#"{"pattern":"x"}"#),
        ("find_files", r#"{"pattern":"late.txt"}"#),
        ("find_files", "{}"),
        ("find_files", r#"{"sort":"size"}"#),
    ] {
        let outcome = fixture.call(name, args).await;
        let shape = fixture.shape(name, &outcome);
        assert_eq!(
            (&shape["truncated"], &shape["reason"]),
            (&json!(true), &json!("walk_limit")),
            "{args}"
        );
        let summary = outcome.summary();
        assert!(summary.contains("the project walk stopped"), "{summary}");
        assert!(
            summary.contains("; to continue, set path to a subfolder"),
            "{summary}"
        );
        assert_eq!(
            summary.contains("larger files may be missing"),
            args.contains("sort"),
            "{summary}"
        );
        assert_eq!(
            shape.get("total"),
            (name == "search").then_some(&Value::Null)
        );
    }
    let found = fixture
        .data("search", r#"{"pattern":"needle","path":"zzz"}"#)
        .await;
    assert_eq!(
        (&found["total"], &found["truncated"]),
        (&json!(1), &json!(false))
    );
    let listed = fixture.data("find_files", r#"{"path":"zzz"}"#).await;
    assert_eq!(
        listed["files"],
        json!([{"path": "zzz/late.txt", "size": 7}])
    );
}

/// Separators inside names that a parser of the printed text would trip over.
#[tokio::test]
async fn unusual_names_stay_whole() {
    use std::os::unix::ffi::OsStrExt;
    let fixture = Fixture::new();
    for name in ["a:1: b.txt", "two\nlines", "sp ace/é\t.rs"] {
        fixture.write(name, "needle\n");
        let found = fixture.data("search", r#"{"pattern":"needle"}"#).await;
        assert_eq!(found["matches"][0]["path"], name);
        assert_eq!(found["counts"][0]["path"], name);
        let listed = fixture.data("find_files", "{}").await;
        assert_eq!(listed["files"][0]["path"], name);
        let args = json!({"path": name}).to_string();
        assert_eq!(fixture.data("read_file", &args).await["path"], name);
        std::fs::remove_file(fixture.root().join(name)).expect("remove");
    }
    // A name that is not UTF-8 is listed with replacements; reading it by that name fails clearly.
    let name = std::ffi::OsStr::from_bytes(b"bad\xff.txt");
    if std::fs::write(fixture.root().join(name), "needle\n").is_ok() {
        let found = fixture.data("search", r#"{"pattern":"needle"}"#).await;
        assert_eq!(found["matches"][0]["path"], "bad\u{fffd}.txt");
        let args = json!({"path": "bad\u{fffd}.txt"}).to_string();
        let read = fixture.call("read_file", &args).await;
        assert!(error_message(&read).contains("does not exist"));
    }
}

#[tokio::test]
async fn an_ignored_folder_above_the_walk_ceiling_hides_no_source() {
    let fixture = Fixture::new();
    fixture.write(".gitignore", "a-out/\n");
    for index in 0..20_100 {
        fixture.write(&format!("a-out/d{}/f{index}.txt", index % 50), "x\n");
    }
    fixture.write("a-out/found.txt", "needle\n");
    fixture.write("src/late.txt", "needle\n");
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    assert_eq!(
        outcome.result().expect("typed").truncation(),
        Truncation::Complete
    );
    assert_eq!(body(&outcome), "src/late.txt:1: needle");
    let inside = r#"{"pattern":"needle","path":"a-out/d1"}"#;
    let inside = fixture.data("search", inside).await;
    assert_eq!(
        (&inside["total"], &inside["truncated"]),
        (&json!(0), &json!(false))
    );
    let ignored = r#"{"pattern":"x","path":"a-out/d1"}"#;
    assert_eq!(fixture.data("search", ignored).await["total"], Value::Null);
    let all = fixture
        .call("search", r#"{"pattern":"needle","include_ignored":true}"#)
        .await;
    assert_eq!(
        all.result().expect("typed").truncation(),
        Truncation::Truncated
    );
    assert!(body(&all).contains("a-out/found.txt:1: needle"));
}

/// The result of a command, its duration checked and removed.
fn command(fixture: &Fixture, outcome: &ToolOutcome) -> Value {
    let mut shape = fixture.shape("run_command", outcome);
    let duration = shape.as_object_mut().expect("object").remove("duration_ms");
    assert!(duration.is_some_and(|value| value.as_u64().is_some_and(|ms| ms < 20_000)));
    shape
}

#[tokio::test]
async fn a_command_reports_how_it_ended_and_what_it_wrote() {
    let fixture = Fixture::new();
    for (line, code, signal, reason, text) in [
        ("echo hi", Some(0), None, None, "hi\n"),
        ("true", Some(0), None, None, ""),
        ("echo out; exit 3", Some(3), None, None, "out\n"),
        (
            "echo before; kill -KILL $$",
            None,
            Some(9),
            None,
            "before\n",
        ),
        (
            "printf 'a\\377b'",
            Some(0),
            None,
            Some("invalid_utf8"),
            "a\u{fffd}b",
        ),
    ] {
        let args = json!({"command": line}).to_string();
        let outcome = fixture.call("run_command", &args).await;
        assert_eq!(
            outcome.status() == &ToolStatus::Ok,
            code == Some(0),
            "{line}"
        );
        let size = if reason.is_some() { 3 } else { text.len() };
        assert_eq!(
            command(&fixture, &outcome),
            json!({"truncated": false, "reason": reason, "exit_code": code, "signal": signal,
                   "size": size, "hint": null}),
            "{line}"
        );
        assert_eq!(body(&outcome), text, "{line}");
    }
}

#[tokio::test]
async fn stdout_and_stderr_are_both_in_the_output() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"echo out; echo err >&2"}"#)
        .await;
    // Pipes interleave in arrival order, which is not fixed.
    let text = body(&outcome);
    assert!(text.contains("out\n") && text.contains("err\n"), "{text:?}");
    assert_eq!(text.len(), 8);
}

#[tokio::test]
async fn timed_out_command_keeps_its_partial_output() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call(
            "run_command",
            r#"{"command":"echo partial; sleep 30","timeout":1}"#,
        )
        .await;
    assert_eq!(outcome.status(), &ToolStatus::TimedOut);
    let shape = command(&fixture, &outcome);
    assert_eq!(
        (&shape["exit_code"], &shape["reason"]),
        (&Value::Null, &json!("timed_out"))
    );
    assert_eq!(body(&outcome), "partial\n");
}

#[tokio::test]
async fn only_a_spool_that_dropped_output_truncates_a_command() {
    let fixture = Fixture::new();
    let args = r#"{"command":"seq 1 5000"}"#;
    let outcome = fixture.call("run_command", args).await;
    // The preview is short, the stored output whole.
    assert!(outcome.truncated());
    let shape = command(&fixture, &outcome);
    let size = fixture.spool.bytes.lock().unwrap().len();
    assert_eq!(
        (&shape["truncated"], &shape["size"]),
        (&json!(false), &json!(size))
    );

    fixture.spool.lossy.store(true, Ordering::Relaxed);
    let outcome = fixture.call("run_command", args).await;
    let shape = command(&fixture, &outcome);
    assert_eq!(
        (&shape["truncated"], &shape["reason"]),
        (&json!(true), &json!("capture_limit"))
    );
    assert_eq!(shape["size"], json!(size));
}

#[tokio::test]
async fn rejected_before_execution_has_no_body() {
    let fixture = Fixture::new();
    for args in [r#"{"command":""}"#, r#"{"command":"true","timeout":0}"#] {
        let outcome = fixture.call("run_command", args).await;
        assert!(matches!(outcome.status(), ToolStatus::Error { .. }));
        assert!(outcome.result().is_none(), "{args}");
    }
    assert!(!error_message(&fixture.call("run_command", r#"{"command":""}"#).await).is_empty());
}

#[tokio::test]
async fn edit_and_write_report_the_lines_they_changed() {
    let fixture = Fixture::new();
    let change = |line: u64, added: u64, removed: u64| json!({"line": line, "added": added, "removed": removed});
    let write = |content: &str| json!({"path": "n.txt", "content": content}).to_string();
    let result = |created: Option<bool>, added: u64, removed: u64, changes: Value| {
        let mut shape = json!({"truncated": false, "reason": null, "path": "n.txt",
                               "added": added, "removed": removed, "changes": changes});
        if let Some(created) = created {
            shape["created"] = json!(created);
        }
        shape
    };
    let created = fixture.data("write", &write("a\nb\nc\nd\ne\n")).await;
    assert_eq!(created, result(Some(true), 5, 0, json!([change(1, 5, 0)])));
    // Two runs in one hunk, and a deletion that shifts what follows.
    let wrote = fixture.data("write", &write("a\nc\nD\nD2\ne\n")).await;
    let changes = json!([change(2, 0, 1), change(3, 2, 1)]);
    assert_eq!(wrote, result(Some(false), 2, 2, changes));
    let same = fixture.data("write", &write("a\nc\nD\nD2\ne\n")).await;
    assert_eq!(same, result(Some(false), 0, 0, json!([])));
    let edited = fixture
        .data("edit", r#"{"path":"n.txt","old":"D2\n","new":""}"#)
        .await;
    assert_eq!(edited, result(None, 0, 1, json!([change(4, 0, 1)])));
}

#[tokio::test]
async fn more_changes_than_a_list_holds_are_cut_but_still_counted() {
    let fixture = Fixture::new();
    let lines = MAX_RESULT_LIST_ITEMS + 1;
    let text = |odd: &str| {
        (0..lines)
            .map(|n| format!("{odd}{n}\nsame{n}\n"))
            .collect::<String>()
    };
    fixture.write("n.txt", text("old"));
    let args = json!({"path": "n.txt", "content": text("new")}).to_string();
    let outcome = fixture.call("write", &args).await;
    let shape = fixture.shape("write", &outcome);
    assert_eq!(
        (&shape["truncated"], &shape["reason"]),
        (&json!(true), &json!("change_limit"))
    );
    assert_eq!(len(&shape["changes"]), MAX_RESULT_LIST_ITEMS);
    assert_eq!(shape["added"], json!(lines));
    // Nothing is missing from the stored text.
    let body = outcome.result().expect("typed").body_truncation();
    assert_eq!(body, Truncation::Complete);
}

#[tokio::test]
async fn failed_edit_and_write_have_no_typed_result() {
    let fixture = Fixture::new();
    fixture.write("n.txt", "x\n");
    let missing = fixture
        .call("edit", r#"{"path":"n.txt","old":"nope","new":"y"}"#)
        .await;
    assert!(missing.result().is_none());
    let escape = fixture
        .call("write", r#"{"path":"../x","content":"y"}"#)
        .await;
    assert!(escape.result().is_none());
}
