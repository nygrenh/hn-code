//! find_files: globs, start folder, ignore rules, bounds, confinement and cancellation.
use std::time::Duration;

use agent::{FieldValue, ResultBody, ToolOutcome, ToolRegistry, ToolStatus, Truncation};
use runtime_base::CancellationToken;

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
    let result = outcome.result().expect("typed result");
    let tool = fixture.registry.get("find_files").expect("tool");
    let signature = tool.descriptor().signature().expect("signature");
    signature.check(result).expect("declared shape");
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
    let result = outcome.result().expect("typed result");
    assert_eq!(result.truncation(), Truncation::Complete);
    assert_eq!(result.field("files"), Some(&FieldValue::Int(5)));
    assert_eq!(result.field("file_limit"), Some(&FieldValue::Int(1000)));
    assert_eq!(result.field("walk_limit"), Some(&FieldValue::Int(20_000)));
    assert_eq!(result.field("reason"), Some(&FieldValue::Null));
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
    ] {
        let outcome = fixture.call("find_files", args).await;
        let told = error_message(&outcome);
        assert!(told.contains(message), "{args}: {told}");
    }
}

#[tokio::test]
async fn a_long_list_is_cut_to_the_first_paths_and_says_so() {
    let fixture = Fixture::new();
    for index in 0..1005 {
        fixture.write(&format!("{}/f{index:04}", index % 2), "");
    }
    let outcome = fixture.call("find_files", "{}").await;
    assert!(
        outcome
            .summary()
            .starts_with("1000 files; truncated at the 1000-file limit, more files exist"),
        "{}",
        outcome.summary()
    );
    let result = outcome.result().expect("typed result");
    assert_eq!(result.truncation(), Truncation::Truncated);
    let field = |name| match result.field(name) {
        Some(FieldValue::Text(text)) => text.clone(),
        other => panic!("{name} is not text: {other:?}"),
    };
    assert_eq!(field("reason"), "file_limit");
    assert!(field("suggestion").contains("set path"));
    let stored = String::from_utf8(fixture.blobs.stored.lock().unwrap()[0].clone()).unwrap();
    assert_eq!(stored.lines().count(), 1000);
    assert!(stored.starts_with("0/f0000\n0/f0002\n"));
    assert!(stored.ends_with("1/f0993"));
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
