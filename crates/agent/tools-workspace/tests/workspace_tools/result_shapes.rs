//! Each tool's typed result: declared shape, field values and truncation meaning.
use std::sync::atomic::Ordering;

use agent::{
    FieldValue, ResultBody, ScriptResult, ToolOutcome, ToolRegistry, ToolStatus, Truncation,
};

use crate::fixtures::{Fixture, error_message};

fn result(outcome: &ToolOutcome) -> &ScriptResult {
    outcome.result().expect("typed result")
}

fn int(result: &ScriptResult, name: &str) -> Option<i64> {
    match result.field(name) {
        Some(FieldValue::Int(value)) => Some(*value),
        Some(FieldValue::Null) => None,
        other => panic!("{name} is not an int: {other:?}"),
    }
}

fn label(result: &ScriptResult, name: &str) -> Option<String> {
    match result.field(name) {
        Some(FieldValue::Text(text)) => Some(text.clone()),
        Some(FieldValue::Null) => None,
        other => panic!("{name} is not text: {other:?}"),
    }
}

fn body(outcome: &ToolOutcome) -> String {
    match result(outcome).body() {
        Some(ResultBody::Text(text)) => text.clone(),
        other => panic!("expected inline text, got {other:?}"),
    }
}

/// Checks the result against the tool's declared signature.
fn conforms(fixture: &Fixture, name: &str, outcome: &ToolOutcome) {
    let tool = fixture.registry.get(name).expect("tool");
    let signature = tool.descriptor().signature().expect("declared signature");
    signature
        .check(result(outcome))
        .unwrap_or_else(|error| panic!("{name}: {error}: {:?}", result(outcome)));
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

#[tokio::test]
async fn read_file_result_conforms() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "one\ntwo\n");
    for args in [
        r#"{"path":"a.txt"}"#,
        r#"{"path":"a.txt","offset":1,"limit":3}"#,
        r#"{"path":"a.txt","range":{"start":2}}"#,
    ] {
        let outcome = fixture.call("read_file", args).await;
        conforms(&fixture, "read_file", &outcome);
    }
}

#[tokio::test]
async fn search_reports_ceilings_and_a_narrowing_suggestion_when_truncated() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "needle\nhay\n");
    let complete = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    let shape = result(&complete);
    assert_eq!(shape.truncation(), Truncation::Complete);
    assert_eq!(int(shape, "matches"), Some(1));
    assert_eq!(int(shape, "match_limit"), Some(200));
    assert_eq!(label(shape, "reason"), None);
    assert_eq!(label(shape, "suggestion"), None);
    conforms(&fixture, "search", &complete);

    fixture.write("many.txt", "needle\n".repeat(500));
    let cut = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    let shape = result(&cut);
    assert_eq!(shape.truncation(), Truncation::Truncated);
    assert_eq!(label(shape, "reason").as_deref(), Some("match_limit"));
    assert!(label(shape, "suggestion").is_some_and(|text| text.contains("narrow")));
    assert!(cut.summary().contains("narrow path_glob"));
    conforms(&fixture, "search", &cut);
}

#[tokio::test]
async fn search_walk_ceiling_is_reported() {
    let fixture = Fixture::new();
    for index in 0..20_100 {
        fixture.write(&format!("d{}/f{index}.txt", index % 50), "x\n");
    }
    fixture.write("zzz/late.txt", "needle\n");
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    let shape = result(&outcome);
    assert_eq!(shape.truncation(), Truncation::Truncated);
    assert_eq!(label(shape, "reason").as_deref(), Some("walk_limit"));
    assert_eq!(int(shape, "walk_limit"), Some(20_000));
    assert!(outcome.summary().contains("the project walk stopped"));
    conforms(&fixture, "search", &outcome);

    let counted = fixture
        .call("search", r#"{"pattern":"x","count_only":true}"#)
        .await;
    let shape = result(&counted);
    assert_eq!(shape.truncation(), Truncation::Truncated);
    assert_eq!(label(shape, "reason").as_deref(), Some("walk_limit"));
    assert!(int(shape, "matches").is_some_and(|matches| (1000..20_100).contains(&matches)));
    assert_eq!(int(shape, "match_limit"), None);
    assert_eq!(body(&counted), "");
    conforms(&fixture, "search", &counted);

    let listed = fixture
        .call("find_files", r#"{"pattern":"late.txt"}"#)
        .await;
    let shape = result(&listed);
    assert_eq!(shape.truncation(), Truncation::Truncated);
    assert_eq!(label(shape, "reason").as_deref(), Some("walk_limit"));
    assert!(listed.summary().starts_with("0 files; truncated"));
    let narrowed = fixture.call("find_files", r#"{"path":"zzz"}"#).await;
    assert_eq!(body(&narrowed), "zzz/late.txt");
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
    assert_eq!(result(&outcome).truncation(), Truncation::Complete);
    assert_eq!(body(&outcome), "src/late.txt:1: needle");
    let all = fixture
        .call("search", r#"{"pattern":"needle","include_ignored":true}"#)
        .await;
    assert_eq!(result(&all).truncation(), Truncation::Truncated);
    assert!(body(&all).contains("a-out/found.txt:1: needle"));
    conforms(&fixture, "search", &all);
}

#[tokio::test]
async fn search_counts_skipped_binary_files_without_truncating() {
    let fixture = Fixture::new();
    fixture.write("bin", [0_u8, 1]);
    fixture.write("a.txt", "needle\n");
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    assert_eq!(int(result(&outcome), "skipped"), Some(1));
    assert_eq!(result(&outcome).truncation(), Truncation::Complete);
}

#[tokio::test]
async fn run_command_exit_zero_shape() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"echo hi"}"#)
        .await;
    let shape = result(&outcome);
    assert_eq!(label(shape, "status").as_deref(), Some("exited"));
    assert_eq!(int(shape, "exitCode"), Some(0));
    assert_eq!(int(shape, "captured_bytes"), Some(3));
    assert_eq!(int(shape, "original_bytes"), Some(3));
    assert_eq!(label(shape, "capture").as_deref(), Some("complete"));
    assert_eq!(body(&outcome), "hi\n");
    conforms(&fixture, "run_command", &outcome);
}

#[tokio::test]
async fn nonzero_exit_keeps_all_output_and_stays_an_error() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call(
            "run_command",
            r#"{"command":"echo out; echo err >&2; exit 3"}"#,
        )
        .await;
    assert!(matches!(outcome.status(), ToolStatus::Error { .. }));
    assert_eq!(outcome.exit_code(), Some(3));
    let shape = result(&outcome);
    assert_eq!(label(shape, "status").as_deref(), Some("exited"));
    assert_eq!(int(shape, "exitCode"), Some(3));
    // Pipes interleave in arrival order, which is not fixed.
    let text = body(&outcome);
    assert!(text.contains("out\n") && text.contains("err\n"), "{text:?}");
    assert_eq!(text.len(), 8);
    conforms(&fixture, "run_command", &outcome);
}

#[tokio::test]
async fn signaled_exit_has_status_and_output_but_no_exit_code() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"echo before; kill -KILL $$"}"#)
        .await;
    assert!(matches!(outcome.status(), ToolStatus::Error { .. }));
    let shape = result(&outcome);
    assert_eq!(label(shape, "status").as_deref(), Some("signaled"));
    assert_eq!(int(shape, "exitCode"), None);
    assert_eq!(int(shape, "signal"), Some(9));
    assert_eq!(body(&outcome), "before\n");
    conforms(&fixture, "run_command", &outcome);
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
    let shape = result(&outcome);
    assert_eq!(label(shape, "status").as_deref(), Some("timed_out"));
    assert_eq!(int(shape, "exitCode"), None);
    assert_eq!(body(&outcome), "partial\n");
    conforms(&fixture, "run_command", &outcome);
}

#[tokio::test]
async fn a_full_spool_with_a_short_preview_is_not_truncated() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"seq 1 5000"}"#)
        .await;
    let shape = result(&outcome);
    assert!(outcome.truncated());
    assert_eq!(shape.truncation(), Truncation::Complete);
    let size = fixture.spool.bytes.lock().unwrap().len() as i64;
    assert_eq!(int(shape, "captured_bytes"), Some(size));
    assert_eq!(int(shape, "original_bytes"), Some(size));
    assert_eq!(label(shape, "capture").as_deref(), Some("complete"));
    conforms(&fixture, "run_command", &outcome);
}

#[tokio::test]
async fn a_spool_that_dropped_output_is_truncated_and_keeps_both_counts() {
    let fixture = Fixture::new();
    fixture.spool.lossy.store(true, Ordering::Relaxed);
    let outcome = fixture
        .call("run_command", r#"{"command":"seq 1 5000"}"#)
        .await;
    let shape = result(&outcome);
    assert_eq!(shape.truncation(), Truncation::Truncated);
    assert_eq!(label(shape, "capture").as_deref(), Some("truncated"));
    assert_eq!(
        label(shape, "capture_loss").as_deref(),
        Some("capture_limit")
    );
    assert!(int(shape, "original_bytes") >= int(shape, "captured_bytes"));
    conforms(&fixture, "run_command", &outcome);
}

#[tokio::test]
async fn invalid_utf8_output_is_flagged() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"printf 'a\\377b'"}"#)
        .await;
    let shape = result(&outcome);
    assert_eq!(shape.field("lossy_utf8"), Some(&FieldValue::Bool(true)));
    assert_eq!(body(&outcome), "a\u{fffd}b");
    conforms(&fixture, "run_command", &outcome);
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
async fn edit_and_write_results_conform() {
    let fixture = Fixture::new();
    let wrote = fixture
        .call("write", r#"{"path":"n.txt","content":"x\n"}"#)
        .await;
    assert_eq!(
        result(&wrote).field("changed"),
        Some(&FieldValue::Bool(true))
    );
    assert_eq!(result(&wrote).truncation(), Truncation::Complete);
    conforms(&fixture, "write", &wrote);
    let edited = fixture
        .call("edit", r#"{"path":"n.txt","old":"x","new":"y"}"#)
        .await;
    assert_eq!(body(&edited), edited.summary());
    conforms(&fixture, "edit", &edited);
    let same = fixture
        .call("write", r#"{"path":"n.txt","content":"y\n"}"#)
        .await;
    assert_eq!(
        result(&same).field("changed"),
        Some(&FieldValue::Bool(false))
    );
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
