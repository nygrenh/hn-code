//! `read_file` byte windows and line ranges: bounds, UTF-8, NUL and resume offsets.
use agent::{FieldValue, ResultBody, ScriptResult, ToolOutcome, ToolStatus, Truncation};
use folder::FileLimits;
use proptest::prelude::*;

use crate::fixtures::{Fixture, error_message};

fn int(result: &ScriptResult, name: &str) -> Option<i64> {
    match result.field(name) {
        Some(FieldValue::Int(value)) => Some(*value),
        Some(FieldValue::Null) => None,
        other => panic!("{name} is not an int: {other:?}"),
    }
}

fn flag(result: &ScriptResult, name: &str) -> bool {
    matches!(result.field(name), Some(FieldValue::Bool(true)))
}

fn text(outcome: &ToolOutcome) -> String {
    match outcome.result().expect("typed result").body() {
        Some(ResultBody::Text(text)) => text.clone(),
        other => panic!("expected inline text, got {other:?}"),
    }
}

/// Reads `path` window by window and returns the text and the offsets seen.
async fn walk(fixture: &Fixture, path: &str, limit: u64) -> (String, Vec<i64>) {
    let (mut all, mut offsets, mut offset) = (String::new(), Vec::new(), 0_i64);
    loop {
        let args = format!(r#"{{"path":"{path}","offset":{offset},"limit":{limit}}}"#);
        let outcome = fixture.call("read_file", &args).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
        let result = outcome.result().expect("typed result");
        assert!(!flag(result, "lossy_utf8"));
        all.push_str(&text(&outcome));
        match int(result, "next_offset") {
            Some(next) => {
                assert!(next > offset, "next_offset must advance");
                offsets.push(next);
                offset = next;
            }
            None => return (all, offsets),
        }
    }
}

#[tokio::test]
async fn byte_window_reports_offsets_and_truncation() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "0123456789");
    let outcome = fixture
        .call("read_file", r#"{"path":"a.txt","offset":2,"limit":4}"#)
        .await;
    let result = outcome.result().expect("typed result");
    assert_eq!(text(&outcome), "2345");
    assert_eq!(int(result, "start_offset"), Some(2));
    assert_eq!(int(result, "next_offset"), Some(6));
    assert_eq!(int(result, "file_size"), Some(10));
    // The caller asked for 4 bytes and got them.
    assert_eq!(result.truncation(), Truncation::Complete);
    let tail = fixture
        .call("read_file", r#"{"path":"a.txt","offset":6}"#)
        .await;
    let result = tail.result().expect("typed result");
    assert_eq!(text(&tail), "6789");
    assert_eq!(int(result, "next_offset"), None);
    assert_eq!(result.truncation(), Truncation::Complete);
}

#[tokio::test]
async fn window_over_the_read_bound_is_truncated_with_a_resume_offset() {
    let fixture = Fixture::with_limits(FileLimits::new(8, 8).expect("limits"));
    fixture.write("a.txt", "abcdefghijklmnop");
    let outcome = fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
    let result = outcome.result().expect("typed result");
    assert_eq!(result.truncation(), Truncation::Truncated);
    assert_eq!(int(result, "next_offset"), Some(8));
    assert!(outcome.summary().contains("continue with offset 8"));
    // An explicit limit above the bound is clamped and says so.
    let clamped = fixture
        .call("read_file", r#"{"path":"a.txt","limit":100}"#)
        .await;
    assert_eq!(
        clamped.result().expect("typed").truncation(),
        Truncation::Truncated
    );
}

#[tokio::test]
async fn windows_keep_utf8_characters_whole() {
    let fixture = Fixture::new();
    let sample = "a\u{e9}\u{20ac}\u{1f600}b".repeat(5);
    fixture.write("u.txt", &sample);
    for limit in [4, 5, 7, 11] {
        let (all, _) = walk(&fixture, "u.txt", limit).await;
        assert_eq!(all, sample, "limit {limit}");
    }
}

#[tokio::test]
async fn limit_smaller_than_one_character_is_a_size_error() {
    let fixture = Fixture::new();
    fixture.write("u.txt", "\u{1f600}");
    let outcome = fixture
        .call("read_file", r#"{"path":"u.txt","limit":3}"#)
        .await;
    assert!(error_message(&outcome).contains("does not fit"));
    assert!(outcome.result().is_none());
}

#[tokio::test]
async fn invalid_utf8_is_replaced_flagged_and_never_stalls() {
    let fixture = Fixture::new();
    fixture.write("bad.txt", [b'a', 0xFF, 0xE2, 0x82, b'b', 0xE2, 0x82]);
    let outcome = fixture
        .call("read_file", r#"{"path":"bad.txt","limit":2}"#)
        .await;
    let result = outcome.result().expect("typed result");
    assert!(flag(result, "lossy_utf8"));
    let mut offset = 0;
    let mut steps = 0;
    loop {
        let args = format!(r#"{{"path":"bad.txt","offset":{offset},"limit":2}}"#);
        let step = fixture.call("read_file", &args).await;
        assert_eq!(step.status(), &ToolStatus::Ok, "{}", step.summary());
        steps += 1;
        assert!(steps < 20, "windows must advance");
        match int(step.result().expect("typed"), "next_offset") {
            Some(next) => {
                assert!(next > offset);
                offset = next;
            }
            None => break,
        }
    }
}

#[tokio::test]
async fn nul_bytes_are_refused_only_inside_the_window() {
    let fixture = Fixture::new();
    fixture.write("n.bin", b"text\0binary");
    let inside = fixture.call("read_file", r#"{"path":"n.bin"}"#).await;
    assert!(error_message(&inside).contains("NUL byte at offset 4"));
    assert!(inside.result().is_none());
    let outside = fixture
        .call("read_file", r#"{"path":"n.bin","offset":0,"limit":4}"#)
        .await;
    assert_eq!(text(&outside), "text");
}

#[tokio::test]
async fn offsets_at_and_past_the_end() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "abc");
    let at_end = fixture
        .call("read_file", r#"{"path":"a.txt","offset":3}"#)
        .await;
    assert_eq!(text(&at_end), "");
    let result = at_end.result().expect("typed result");
    assert_eq!(int(result, "next_offset"), None);
    assert_eq!(result.truncation(), Truncation::Complete);
    let past = fixture
        .call("read_file", r#"{"path":"a.txt","offset":4}"#)
        .await;
    assert!(error_message(&past).contains("past the end"));
    fixture.write("empty.txt", "");
    let empty = fixture.call("read_file", r#"{"path":"empty.txt"}"#).await;
    assert_eq!(text(&empty), "");
}

#[tokio::test]
async fn range_excludes_byte_window_arguments() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "a\nb\n");
    for extra in [r#""offset":0"#, r#""limit":1"#] {
        let args = format!(r#"{{"path":"a.txt","range":{{"start":1}},{extra}}}"#);
        let outcome = fixture.call("read_file", &args).await;
        assert!(
            error_message(&outcome).contains("cannot be combined"),
            "{extra}"
        );
    }
    let zero = fixture
        .call("read_file", r#"{"path":"a.txt","limit":0}"#)
        .await;
    assert!(error_message(&zero).contains("at least 1"));
}

#[tokio::test]
async fn line_range_reports_lines_and_its_end_is_not_truncation() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "one\ntwo\nthree\nfour");
    let middle = fixture
        .call(
            "read_file",
            r#"{"path":"a.txt","range":{"start":2,"end":3}}"#,
        )
        .await;
    let result = middle.result().expect("typed result");
    assert_eq!(text(&middle), "two\nthree\n");
    assert_eq!(result.truncation(), Truncation::Complete);
    assert_eq!(int(result, "line_start"), Some(2));
    assert_eq!(int(result, "line_end"), Some(3));
    assert_eq!(int(result, "start_offset"), Some(4));
    assert_eq!(int(result, "next_offset"), Some(14));
    assert_eq!(int(result, "total_lines"), None);
    let tail = fixture
        .call(
            "read_file",
            r#"{"path":"a.txt","range":{"start":3,"end":99}}"#,
        )
        .await;
    let result = tail.result().expect("typed result");
    assert_eq!(text(&tail), "three\nfour");
    assert_eq!(result.truncation(), Truncation::Complete);
    assert_eq!(int(result, "total_lines"), Some(4));
    assert_eq!(int(result, "next_offset"), None);
}

#[tokio::test]
async fn line_range_scans_past_many_chunks() {
    let fixture = Fixture::new();
    let contents: String = (1..=30_000).map(|n| format!("line {n}\n")).collect();
    fixture.write("big.txt", &contents);
    let outcome = fixture
        .call(
            "read_file",
            r#"{"path":"big.txt","range":{"start":29000,"end":29002}}"#,
        )
        .await;
    assert_eq!(text(&outcome), "line 29000\nline 29001\nline 29002\n");
}

#[tokio::test]
async fn line_range_beyond_the_budget_names_the_byte_alternative() {
    let fixture = Fixture::with_limits(FileLimits::new(16, 16).expect("limits"));
    fixture.write("a.txt", "0123456789\n".repeat(10));
    let outcome = fixture
        .call("read_file", r#"{"path":"a.txt","range":{"start":9}}"#)
        .await;
    let message = error_message(&outcome);
    assert!(message.contains("offset and limit"), "{message}");
    assert!(outcome.result().is_none());
}

#[tokio::test]
async fn line_range_cut_by_the_budget_is_truncated_at_a_line_boundary() {
    let fixture = Fixture::with_limits(FileLimits::new(30, 30).expect("limits"));
    fixture.write("a.txt", "0123456789\n".repeat(10));
    let outcome = fixture
        .call("read_file", r#"{"path":"a.txt","range":{"start":2}}"#)
        .await;
    let result = outcome.result().expect("typed result");
    assert_eq!(result.truncation(), Truncation::Truncated);
    assert_eq!(text(&outcome), "0123456789\n".to_owned());
    assert_eq!(int(result, "next_offset"), Some(22));
    assert_eq!(int(result, "line_end"), Some(2));
}

#[tokio::test]
async fn one_line_longer_than_the_budget_is_an_error_with_the_byte_alternative() {
    let fixture = Fixture::with_limits(FileLimits::new(8, 8).expect("limits"));
    fixture.write("a.txt", format!("{}\nshort\n", "x".repeat(40)));
    let outcome = fixture
        .call("read_file", r#"{"path":"a.txt","range":{"start":1}}"#)
        .await;
    let message = error_message(&outcome);
    assert!(message.contains("offset 0 and limit"), "{message}");
    // The byte window still advances through the long line.
    let (all, _) = walk(&fixture, "a.txt", 8).await;
    assert_eq!(all, format!("{}\nshort\n", "x".repeat(40)));
}

#[tokio::test]
async fn line_range_outside_the_file_and_on_an_empty_file() {
    let fixture = Fixture::new();
    fixture.write("empty.txt", "");
    let outcome = fixture
        .call("read_file", r#"{"path":"empty.txt","range":{"start":1}}"#)
        .await;
    assert!(error_message(&outcome).contains("outside the file's 0 lines"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn windows_reassemble_any_valid_text(
        sample in "[a-z\u{e9}\u{20ac}\u{1f600}\n ]{0,200}",
        limit in 4_u64..40,
    ) {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        runtime.block_on(async {
            let fixture = Fixture::new();
            fixture.write("p.txt", &sample);
            let (all, offsets) = walk(&fixture, "p.txt", limit).await;
            assert_eq!(all, sample);
            assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
        });
    }
}
