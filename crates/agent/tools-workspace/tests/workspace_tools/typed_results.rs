//! The typed script-facing result of each tool, derived from its own data.
use agent::{FieldValue, ResultBody, Truncation};

use crate::fixtures::Fixture;

#[tokio::test]
async fn read_file_result_is_the_body_without_the_header() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "one\ntwo\n");
    let outcome = fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
    let result = outcome.result().expect("typed result");
    assert_eq!(result.truncation(), Truncation::Complete);
    assert!(matches!(result.body(), Some(ResultBody::Text(text)) if text == "one\ntwo\n"));
}

#[tokio::test]
async fn read_file_result_of_a_large_file_is_the_stored_blob() {
    let fixture = Fixture::new();
    fixture.write("big.txt", "line\n".repeat(2000));
    let outcome = fixture.call("read_file", r#"{"path":"big.txt"}"#).await;
    let result = outcome.result().expect("typed result");
    let blob = outcome.output().expect("stored body");
    assert!(matches!(result.body(), Some(ResultBody::Blob(stored)) if stored == blob));
    assert_eq!(result.truncation(), Truncation::Complete);
}

#[tokio::test]
async fn search_keeps_the_matches_as_text_for_people() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "needle one\nhay\n");
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    let result = outcome.result().expect("typed result");
    assert!(
        matches!(result.body(), Some(ResultBody::Text(text)) if text.contains("needle one") && !text.contains("matches in"))
    );
}

#[tokio::test]
async fn run_command_result_has_output_and_exit_code() {
    let fixture = Fixture::new();
    let ok = fixture
        .call("run_command", r#"{"command":"echo hi"}"#)
        .await;
    let result = ok.result().expect("typed result");
    assert_eq!(result.field("exit_code"), Some(&FieldValue::Int(0)));
    assert!(matches!(result.body(), Some(ResultBody::Text(text)) if text == "hi\n"));
    let failed = fixture
        .call("run_command", r#"{"command":"echo nope; exit 3"}"#)
        .await;
    let result = failed.result().expect("typed result");
    assert_eq!(result.field("exit_code"), Some(&FieldValue::Int(3)));
    assert!(matches!(result.body(), Some(ResultBody::Text(text)) if text == "nope\n"));
}

#[tokio::test]
async fn run_command_large_output_result_is_the_spool_blob() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"seq 1 5000"}"#)
        .await;
    let result = outcome.result().expect("typed result");
    let blob = outcome.output().expect("spool blob");
    assert!(matches!(result.body(), Some(ResultBody::Blob(stored)) if stored == blob));
    // The tail preview is short, but the spool holds everything.
    assert_eq!(result.truncation(), Truncation::Complete);
}

#[tokio::test]
async fn edit_and_write_results_report_the_change() {
    let fixture = Fixture::new();
    let wrote = fixture
        .call("write", r#"{"path":"n.txt","content":"x\n"}"#)
        .await;
    let result = wrote.result().expect("typed result");
    assert_eq!(result.field("created"), Some(&FieldValue::Bool(true)));
    assert!(matches!(result.body(), Some(ResultBody::Text(text)) if text == wrote.summary()));
    let edited = fixture
        .call("edit", r#"{"path":"n.txt","old":"x","new":"y"}"#)
        .await;
    assert!(edited.result().is_some());
}

#[tokio::test]
async fn failed_calls_have_no_typed_result() {
    let fixture = Fixture::new();
    let outcome = fixture.call("read_file", r#"{"path":"missing.txt"}"#).await;
    assert!(outcome.result().is_none());
}
