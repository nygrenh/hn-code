//! What a write replaces: its base, its diff, and what the calling script has seen.
use std::{fs, time::SystemTime};

use agent::{FileChange, LineOp, Prepared, StructuredDiff, ToolStatus};
use folder::FileLimits;
use serde_json::{Value, json};

use crate::fixtures::{Fixture, error_message, symlink};

const READ_AGAIN: &str = "'a.txt' changed after this script read it. Read it again, redo your \
                          change and write again.";

fn write(path: &str, content: &str) -> String {
    json!({ "path": path, "content": content }).to_string()
}

async fn plan(fixture: &Fixture, path: &str, content: &str) -> Prepared {
    let args = write(path, content);
    fixture.propose("write", &args).await.expect("planned")
}

fn base(prepared: &Prepared) -> Value {
    let args: Value = serde_json::from_str(prepared.args.as_str()).expect("json");
    args.as_object().expect("object")["base"].clone()
}

fn lines(diff: &StructuredDiff) -> Vec<(LineOp, &str)> {
    let lines = diff.files[0].hunks.iter().flat_map(|hunk| &hunk.lines);
    lines.map(|line| (line.op, line.text.as_str())).collect()
}

#[tokio::test]
async fn a_plan_shows_the_real_change_and_names_what_it_replaces() {
    let fixture = Fixture::new();
    let new = plan(&fixture, "deep/er/new.txt", "one\n").await;
    assert_eq!(base(&new), Value::Null);
    let diff = new.diff.expect("diff");
    assert_eq!(diff.files[0].change, FileChange::Added);
    assert_eq!(diff.files[0].path, "deep/er/new.txt");
    assert_eq!(lines(&diff), [(LineOp::Insert, "one")]);
    assert!(!fixture.root().join("deep").exists(), "nothing is written");
    let ran = fixture.run("write", new.args.as_str()).await;
    assert_eq!(ran.status(), &ToolStatus::Ok);
    assert_eq!(fixture.read("deep/er/new.txt"), "one\n");

    fixture.write("dos.txt", "a\r\nb\r\n");
    let dos = plan(&fixture, "dos.txt", "a\r\nc\r\n").await;
    assert!(base(&dos).is_string());
    let diff = dos.diff.expect("diff");
    assert_eq!(diff.files[0].change, FileChange::Modified);
    assert_eq!(
        lines(&diff),
        [
            (LineOp::Context, "a"),
            (LineOp::Delete, "b"),
            (LineOp::Insert, "c")
        ]
    );
    let ran = fixture.run("write", dos.args.as_str()).await;
    assert_eq!(ran.diff().expect("diff").0, &diff);
    assert_eq!(fixture.read("dos.txt"), "a\r\nc\r\n");
}

#[tokio::test]
async fn a_file_that_changed_during_the_approval_is_left_alone() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "old\n");
    let changed = plan(&fixture, "a.txt", "mine\n").await;
    let created = plan(&fixture, "new.txt", "mine\n").await;
    let deleted = plan(&fixture, "a.txt", "mine\n").await;
    fixture.write("a.txt", "theirs\n");
    fixture.write("new.txt", "theirs\n");
    for plan in [&changed, &created] {
        let ran = fixture.run("write", plan.args.as_str()).await;
        assert!(error_message(&ran).contains("changed after this write was checked"));
        assert!(ran.diff().is_none());
    }
    assert_eq!(fixture.read("a.txt"), "theirs\n");
    assert_eq!(fixture.read("new.txt"), "theirs\n");
    fs::remove_file(fixture.root().join("a.txt")).expect("remove");
    let ran = fixture.run("write", deleted.args.as_str()).await;
    assert!(matches!(ran.status(), ToolStatus::Error { .. }));
    assert!(!fixture.root().join("a.txt").exists());
}

#[tokio::test]
async fn a_link_swapped_during_the_approval_leads_nowhere() {
    let fixture = Fixture::new();
    fixture.write("dir/secret", "needle secret\n");
    let planned = plan(&fixture, "dir/secret", "mine\n").await;
    fs::remove_dir_all(fixture.root().join("dir")).expect("remove");
    symlink(&fixture.outside(), &fixture.root().join("dir"));
    let ran = fixture.run("write", planned.args.as_str()).await;
    assert!(error_message(&ran).contains("outside the workspace"));
    let secret = fs::read_to_string(fixture.outside().join("secret")).expect("secret");
    assert_eq!(secret, "needle secret\n");
}

#[tokio::test]
async fn hidden_arguments_come_only_from_the_plan() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "old\n");
    let unplanned = fixture.run("write", &write("a.txt", "x")).await;
    assert!(error_message(&unplanned).contains("base"));
    for forged in [Value::Null, json!("00"), json!(1)] {
        let args = json!({ "path": "a.txt", "content": "x", "base": forged }).to_string();
        let refused = fixture.prepare("write", &args).await;
        assert!(refused.expect_err("forged").contains("base"));
    }
    assert_eq!(fixture.read("a.txt"), "old\n");
}

#[tokio::test]
async fn the_size_limit_is_named_and_exact() {
    let fixture = Fixture::with_limits(FileLimits::new(8, 4).expect("limits"));
    fixture
        .prepare("write", &write("a", "1234"))
        .await
        .expect("prepared");
    let more = fixture.prepare("write", &write("a", "12345")).await;
    assert!(
        more.expect_err("too large")
            .starts_with("the text for 'a' is")
    );
    fixture.write("large", "123456789");
    let large = fixture.prepare("write", &write("large", "1")).await;
    assert!(large.expect_err("existing").contains("read limit"));

    let fixture = Fixture::new();
    let four = 4 * 1024 * 1024;
    let at_limit = fixture.call("write", &write("a", &"x".repeat(four))).await;
    assert_eq!(at_limit.status(), &ToolStatus::Ok);
    let more = write("a", &"y".repeat(four + 1));
    assert_eq!(
        error_message(&fixture.call("write", &more).await),
        "the text for 'a' is 5 MiB; the limit is 4 MiB."
    );
    assert!(fixture.read("a").starts_with('x'));
}

#[tokio::test]
async fn a_script_cannot_write_from_text_that_is_out_of_date() {
    let fixture = Fixture::of_script();
    for read in [
        r#"{"path":"a.txt"}"#,
        r#"{"path":"a.txt","range":{"start":1}}"#,
        r#"{"path":"a.txt","limit":2}"#,
    ] {
        fixture.write("a.txt", "one\ntwo\n");
        fixture.call("read_file", read).await;
        // As a formatter would.
        fixture.write("a.txt", "one\n  two\n");
        let refused = fixture.prepare("write", &write("a.txt", "x")).await;
        assert_eq!(refused.expect_err(read), READ_AGAIN, "{read}");
        fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
        let again = fixture.call("write", &write("a.txt", "x")).await;
        assert_eq!(again.status(), &ToolStatus::Ok, "{read}");
    }
    // Other files, and files that are gone, hold nothing the script has seen.
    fixture.write("other.txt", "never read");
    fixture
        .prepare("write", &write("other.txt", "x"))
        .await
        .expect("prepared");
    fs::remove_file(fixture.root().join("a.txt")).expect("remove");
    fixture
        .prepare("write", &write("a.txt", "x"))
        .await
        .expect("prepared");
}

#[tokio::test]
async fn the_same_content_with_another_time_passes_after_a_whole_read_only() {
    let fixture = Fixture::of_script();
    let touch = || {
        let path = fixture.root().join("a.txt");
        let file = fs::File::options().write(true).open(path).expect("open");
        file.set_modified(SystemTime::UNIX_EPOCH).expect("touch");
    };
    fixture.write("a.txt", "one\ntwo\n");
    fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
    touch();
    fixture
        .prepare("write", &write("a.txt", "x"))
        .await
        .expect("prepared");
    fixture.write("a.txt", "one\ntwo\n");
    let part = r#"{"path":"a.txt","range":{"start":1,"end":1}}"#;
    fixture.call("read_file", part).await;
    fixture
        .prepare("write", &write("a.txt", "x"))
        .await
        .expect("prepared");
    touch();
    let refused = fixture.prepare("write", &write("a.txt", "x")).await;
    assert_eq!(refused.expect_err("unknown rest"), READ_AGAIN);
}

#[tokio::test]
async fn own_writes_and_edits_are_known_and_searches_are_not_reads() {
    let fixture = Fixture::of_script();
    fixture.write("a.txt", "one\n");
    fixture.call("read_file", r#"{"path":"a.txt"}"#).await;
    let edit = r#"{"path":"a.txt","old":"one","new":"two"}"#;
    for (tool, args) in [
        ("edit", edit.to_owned()),
        ("write", write("a.txt", "three\n")),
        ("write", write("a.txt", "four\n")),
    ] {
        let done = fixture.call(tool, &args).await;
        assert_eq!(done.status(), &ToolStatus::Ok, "{tool}: {}", done.summary());
    }
    fixture.write("a.txt", "theirs\n");
    fixture.call("search", r#"{"pattern":"theirs"}"#).await;
    let refused = fixture.prepare("write", &write("a.txt", "x")).await;
    assert_eq!(refused.expect_err("not read"), READ_AGAIN);
}
