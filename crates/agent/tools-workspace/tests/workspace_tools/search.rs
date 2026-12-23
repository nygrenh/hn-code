//! search: matching, globs, bounds and confinement.
use std::fmt::Write as _;

use agent::{MAX_TOOL_SUMMARY_BYTES, ToolStatus};

use crate::fixtures::{Fixture, error_message, symlink};

#[tokio::test]
async fn search_reports_matching_lines_with_paths_and_numbers() {
    let fixture = Fixture::new();
    fixture.write("src/a.rs", "fn needle() {}\nother\n");
    fixture.write("src/b.txt", "no\nneedle here\n");
    fixture.write("docs/c.md", "nothing\n");
    let outcome = fixture.call("search", r#"{"pattern":"need.e"}"#).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok);
    assert_eq!(
        outcome.summary(),
        "2 matches in 2 files\nsrc/a.rs:1: fn needle() {}\nsrc/b.txt:2: needle here"
    );
}

#[tokio::test]
async fn search_glob_limits_files_by_name_or_path() {
    let fixture = Fixture::new();
    fixture.write("src/a.rs", "needle\n");
    fixture.write("src/deep/b.rs", "needle\n");
    fixture.write("src/b.txt", "needle\n");
    let by_name = fixture
        .call("search", r#"{"pattern":"needle","path_glob":"*.rs"}"#)
        .await;
    assert!(by_name.summary().starts_with("2 matches in 2 files"));
    let by_path = fixture
        .call("search", r#"{"pattern":"needle","path_glob":"src/*.rs"}"#)
        .await;
    assert_eq!(
        by_path.summary(),
        "1 matches in 1 files\nsrc/a.rs:1: needle"
    );
    let spanning = fixture
        .call("search", r#"{"pattern":"needle","path_glob":"src/**/b.*"}"#)
        .await;
    assert!(spanning.summary().starts_with("2 matches in 2 files"));
}

#[tokio::test]
async fn literal_search_escapes_regex_syntax_and_bad_regex_is_an_error_outcome() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "a.b(c)\naxb(c)\n");
    let literal = fixture
        .call("search", r#"{"pattern":"a.b(c)","literal":true}"#)
        .await;
    assert_eq!(literal.summary(), "1 matches in 1 files\na.txt:1: a.b(c)");
    let invalid = fixture.call("search", r#"{"pattern":"a(b"}"#).await;
    assert!(error_message(&invalid).contains("invalid pattern"));
    let empty = fixture.call("search", r#"{"pattern":""}"#).await;
    assert!(matches!(empty.status(), ToolStatus::Error { .. }));
}

#[tokio::test]
async fn search_stops_at_its_match_bound_and_bounds_the_summary() {
    let fixture = Fixture::new();
    let mut contents = String::new();
    for line in 0..500 {
        writeln!(contents, "needle {line}").unwrap();
    }
    fixture.write("many.txt", &contents);
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok);
    assert!(
        outcome
            .summary()
            .starts_with("200 matches in 1 files; truncated at the 200-match limit")
    );
    assert!(outcome.summary().len() <= MAX_TOOL_SUMMARY_BYTES);
    let blob = fixture.blobs.stored.lock().unwrap()[0].clone();
    let text = String::from_utf8(blob).unwrap();
    assert_eq!(text.lines().count(), 200);
    assert!(text.ends_with("many.txt:200: needle 199"));
}

#[tokio::test]
async fn search_never_follows_symlinks_or_reads_git_metadata() {
    let fixture = Fixture::new();
    symlink(
        &fixture.outside().join("secret"),
        &fixture.root().join("link"),
    );
    symlink(&fixture.outside(), &fixture.root().join("dir"));
    fixture.write(".git/config", "needle\n");
    fixture.write("inside.txt", "needle\n");
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    assert_eq!(
        outcome.summary(),
        "1 matches in 1 files\ninside.txt:1: needle"
    );
}

#[tokio::test]
async fn search_skips_binary_files_and_counts_them() {
    let fixture = Fixture::new();
    fixture.write("bin", b"needle\0\n");
    let outcome = fixture.call("search", r#"{"pattern":"needle"}"#).await;
    assert_eq!(
        outcome.summary(),
        "0 matches in 0 files; skipped 1 large or binary files\n"
    );
}

#[tokio::test]
async fn max_matches_moves_the_match_bound() {
    let fixture = Fixture::new();
    fixture.write("many.txt", "needle\n".repeat(6000));
    for limit in [1, 5000] {
        let args = format!(r#"{{"pattern":"needle","max_matches":{limit}}}"#);
        let outcome = fixture.call("search", &args).await;
        let start = format!("{limit} matches in 1 files; truncated at the {limit}-match limit");
        assert!(outcome.summary().starts_with(&start));
    }
    // Every kept line reaches the stored body.
    let blob = fixture.blobs.stored.lock().unwrap().last().unwrap().clone();
    assert_eq!(String::from_utf8(blob).unwrap().lines().count(), 5000);
    fixture.write("many.txt", "needle\n".repeat(300));
    let whole = fixture
        .call("search", r#"{"pattern":"needle","max_matches":300}"#)
        .await;
    assert!(whole.summary().starts_with("300 matches in 1 files ["));
}

#[tokio::test]
async fn invalid_match_limits_are_refused() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "needle\n");
    for (extra, wanted) in [
        (r#""max_matches":0"#, "max_matches must be 1 to 5000"),
        (r#""max_matches":5001"#, "max_matches must be 1 to 5000"),
        (r#""max_matches":-1"#, "invalid"),
        (r#""count_only":"yes""#, "invalid"),
        (
            r#""max_matches":200,"count_only":true"#,
            "leave out max_matches",
        ),
    ] {
        let args = format!(r#"{{"pattern":"needle",{extra}}}"#);
        let outcome = fixture.call("search", &args).await;
        let message = error_message(&outcome);
        assert!(message.contains(wanted), "{extra}: {message}");
    }
}

#[tokio::test]
async fn count_only_counts_past_the_match_bound_without_text() {
    let fixture = Fixture::new();
    fixture.write("many.txt", "needle\nhay\n".repeat(6000));
    fixture.write("one.txt", "needle needle\n");
    fixture.write("none.txt", "hay\n");
    let outcome = fixture
        .call("search", r#"{"pattern":"needle","count_only":true}"#)
        .await;
    assert_eq!(outcome.summary(), "6001 matches in 2 files\n");
    assert!(outcome.output().is_none());
}
