//! find_files: globs, start folder, ignore rules, bounds, confinement and cancellation.
use std::time::Duration;

use agent::{MAX_RESULT_LIST_ITEMS, ResultBody, ToolOutcome, ToolStatus};
use runtime_base::CancellationToken;
use serde_json::json;

use crate::fixtures::{Fixture, error_message, symlink};

fn project() -> Fixture {
    let fixture = Fixture::new();
    for path in [
        "src/z.rs",
        "src/deep/a.rs",
        "README.md",
        ".github/ci.yml",
        "target/out.rs",
        ".git/config",
    ] {
        fixture.write(path, "x\n");
    }
    fixture.write(".gitignore", "target/\n");
    symlink(&fixture.outside(), &fixture.root().join("link"));
    fixture
}

/// Checks the typed result against the signature and returns its body.
fn body(fixture: &Fixture, outcome: &ToolOutcome) -> String {
    fixture.shape("find_files", outcome);
    let result = outcome.result().expect("typed result");
    match result.body() {
        Some(ResultBody::Text(text)) => text.clone(),
        other => panic!("expected inline text, got {other:?}"),
    }
}

#[tokio::test]
async fn without_arguments_every_unignored_file_is_listed_in_path_order() {
    let fixture = project();
    let outcome = fixture.call("find_files", "{}").await;
    assert_eq!(
        outcome.summary(),
        "5 files\n.github/ci.yml\n.gitignore\nREADME.md\nsrc/deep/a.rs\nsrc/z.rs"
    );
    let text = body(&fixture, &outcome);
    assert_eq!(text.lines().count(), 5);
    let shape = fixture.shape("find_files", &outcome);
    let file = |path: &str, size: u64| json!({"path": path, "size": size});
    assert_eq!(
        shape,
        json!({
            "truncated": false,
            "reason": null,
            "files": [
                file(".github/ci.yml", 2),
                file(".gitignore", 8),
                file("README.md", 2),
                file("src/deep/a.rs", 2),
                file("src/z.rs", 2),
            ],
        })
    );
}

#[tokio::test]
async fn pattern_path_and_include_ignored_choose_the_files() {
    let fixture = project();
    for (args, expected) in [
        (r#"{"pattern":"*.rs"}"#, "src/deep/a.rs\nsrc/z.rs"),
        (r#"{"pattern":"src/*.rs"}"#, "src/z.rs"),
        (r#"{"path":"./src/deep"}"#, "src/deep/a.rs"),
        (r#"{"path":"src","pattern":"src/*.rs"}"#, "src/z.rs"),
        (r#"{"path":"src","pattern":"deep/*.rs"}"#, ""),
        (
            r#"{"pattern":"*.rs","include_ignored":true}"#,
            "src/deep/a.rs\nsrc/z.rs\ntarget/out.rs",
        ),
        (r#"{"path":"target"}"#, "target/out.rs"),
        (r#"{"pattern":"config","include_ignored":true}"#, ""),
    ] {
        let outcome = fixture.call("find_files", args).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{args}");
        assert_eq!(body(&fixture, &outcome), expected, "{args}");
        let shape = fixture.shape("find_files", &outcome);
        let files = shape["files"].as_array().expect("files");
        let paths: Vec<_> = files.iter().map(|file| file["path"].as_str()).collect();
        assert_eq!(paths, expected.lines().map(Some).collect::<Vec<_>>());
    }
}

#[tokio::test]
async fn bad_globs_and_paths_are_error_outcomes() {
    let fixture = project();
    let long = format!(r#"{{"pattern":"{}"}}"#, "a".repeat(1025));
    for (args, message) in [
        (r#"{"pattern":""}"#, "pattern must be"),
        (long.as_str(), "pattern must be"),
        (r#"{"path":"../outside"}"#, "leaves the workspace"),
        (r#"{"path":"/etc"}"#, "leaves the workspace"),
        (r#"{"path":"link"}"#, "outside the workspace"),
        (r#"{"path":".git"}"#, "git metadata"),
        (r#"{"path":"missing"}"#, "does not exist"),
        (r#"{"path":"README.md"}"#, "not a directory"),
        (r#"{"glob":"*"}"#, "invalid arguments"),
        (
            r#"{"sort":"mtime"}"#,
            "unknown variant `mtime`, expected `path` or `size`",
        ),
    ] {
        let outcome = fixture.call("find_files", args).await;
        let told = error_message(&outcome);
        assert!(told.contains(message), "{args}: {told}");
    }
}

#[tokio::test]
async fn a_long_list_is_cut_to_the_first_paths_and_says_so() {
    let fixture = Fixture::new();
    for index in 0..MAX_RESULT_LIST_ITEMS + 5 {
        fixture.write(&format!("{}/f{index:04}", index % 2), "");
    }
    let outcome = fixture.call("find_files", "{}").await;
    assert!(
        outcome
            .summary()
            .starts_with("5000 files; truncated at the 5000-file limit, more files exist; "),
        "{}",
        outcome.summary()
    );
    assert!(outcome.summary().contains("set path to a subfolder"));
    let shape = fixture.shape("find_files", &outcome);
    assert_eq!(shape["truncated"], true);
    assert_eq!(shape["reason"], "file_limit");
    assert_eq!(shape["files"].as_array().expect("files").len(), 5000);
    assert_eq!(shape["files"][4999]["path"], "1/f4993");
    let stored = String::from_utf8(fixture.blobs.stored.lock().unwrap()[0].clone()).unwrap();
    assert_eq!(stored.lines().count(), 5000);
    assert!(stored.starts_with("0/f0000\n0/f0002\n"));
    assert!(stored.ends_with("1/f4993"));
}

#[tokio::test]
async fn sorted_by_size_the_largest_files_survive_the_cut() {
    let fixture = Fixture::new();
    for index in 0..MAX_RESULT_LIST_ITEMS + 5 {
        fixture.write(&format!("f{index:04}"), "x");
    }
    fixture.write("a/small", "");
    fixture.write("y/tie", "four");
    fixture.write("b/tie", "four");
    fixture.write("z/last", "largest");
    let by_path = fixture.data("find_files", r#"{"sort":"path"}"#).await;
    assert_eq!(by_path, fixture.data("find_files", "{}").await);
    assert_eq!(by_path["files"][0]["path"], "a/small");
    assert!(!by_path.to_string().contains("z/last"));

    fixture.blobs.stored.lock().unwrap().clear();
    let outcome = fixture.call("find_files", r#"{"sort":"size"}"#).await;
    let summary = outcome.summary();
    assert!(
        summary.contains("5000-file limit, more files exist, none of them larger;"),
        "{summary}"
    );
    let shape = fixture.shape("find_files", &outcome);
    assert_eq!(shape["reason"], "file_limit");
    let files = shape["files"].as_array().expect("files");
    assert_eq!(files.len(), MAX_RESULT_LIST_ITEMS);
    let paths: Vec<_> = files.iter().filter_map(|f| f["path"].as_str()).collect();
    assert_eq!(paths[..4], ["z/last", "b/tie", "y/tie", "f0000"]);
    assert_eq!(paths[MAX_RESULT_LIST_ITEMS - 1], "f4996");
    let stored = String::from_utf8(fixture.blobs.stored.lock().unwrap()[0].clone()).unwrap();
    assert_eq!(stored.lines().collect::<Vec<_>>(), paths);
}

/// Long paths fill the bytes of a result before its rows.
#[tokio::test]
async fn sorted_by_size_the_byte_limit_drops_only_smaller_files() {
    let fixture = Fixture::new();
    let folder = "d".repeat(200);
    for index in 0..3000 {
        fixture.write(&format!("{folder}/f{index:04}"), "x");
    }
    fixture.write("z", "largest");
    let outcome = fixture.call("find_files", r#"{"sort":"size"}"#).await;
    assert!(outcome.summary().contains("none of them larger"));
    let shape = fixture.shape("find_files", &outcome);
    assert_eq!(shape["reason"], "size_limit");
    assert_eq!(shape["files"][0], json!({"path": "z", "size": 7}));
}

#[tokio::test]
async fn a_cancelled_or_expired_call_lists_nothing() {
    let fixture = project();
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = fixture
        .call_with("find_files", "{}", token, Duration::from_secs(10))
        .await;
    assert_eq!(cancelled.status(), &ToolStatus::Cancelled);
    let expired = fixture
        .call_with("find_files", "{}", CancellationToken::new(), Duration::ZERO)
        .await;
    assert_eq!(expired.status(), &ToolStatus::TimedOut);
    assert!(expired.result().is_none());
}
