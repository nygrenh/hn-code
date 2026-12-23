//! The one form of a call's arguments: `cwd` of commands and absolute paths.
use std::fs;

use agent::{PolicySubject, ToolArgs, ToolRegistry, ToolStatus};
use json_base::serde_json::{self, Value};

use crate::fixtures::{Fixture, error_message, symlink};

fn json(args: &ToolArgs) -> Value {
    serde_json::from_str(args.as_str()).expect("json")
}

fn command(command: &str, cwd: &str) -> String {
    format!(r#"{{"command":"{command}","cwd":"{cwd}"}}"#)
}

fn subject(fixture: &Fixture, name: &str, args: &ToolArgs) -> PolicySubject {
    let tool = fixture.registry.get(name).expect("tool");
    tool.policy_subject(args)
}

#[tokio::test]
async fn a_cwd_that_names_the_root_is_as_if_left_out() {
    let fixture = Fixture::new();
    fixture.write("marker", "");
    let link = fixture.root().with_file_name("link");
    symlink(&fixture.root(), &link);
    let plain = r#"{"command":"ls"}"#;
    let root = fixture.root().display().to_string();
    let link = link.display().to_string();
    for cwd in ["", ".", "./", "././", &root, &format!("{root}/"), &link] {
        let args = command("ls", cwd);
        let prepared = fixture.prepare("run_command", &args).await.expect(cwd);
        assert_eq!(prepared.as_str(), plain, "{cwd:?}");
        let ran = fixture.call("run_command", prepared.as_str()).await;
        assert_eq!(ran.output_preview(), "marker\n", "{cwd:?}");
    }
    let untouched = r#"{ "timeout": 5, "command": "ls" }"#;
    let prepared = fixture.prepare("run_command", untouched).await;
    assert_eq!(prepared.expect("prepared").as_str(), untouched);
}

#[tokio::test]
async fn every_spelling_of_a_subfolder_is_one_call_that_runs_there() {
    let fixture = Fixture::new();
    fixture.write("crates/foo/marker", "");
    let absolute = fixture.root().join("crates/foo").display().to_string();
    for cwd in ["crates/foo", "./crates//foo/", &absolute] {
        let args = command("ls", cwd);
        let prepared = fixture.prepare("run_command", &args).await.expect(cwd);
        assert_eq!(
            prepared.as_str(),
            r#"{"cwd":"crates/foo","command":"ls"}"#,
            "{cwd}"
        );
        let ran = fixture.call("run_command", prepared.as_str()).await;
        assert_eq!(ran.status(), &ToolStatus::Ok, "{cwd}");
        assert_eq!(ran.output_preview(), "marker\n", "{cwd}");
    }
}

#[tokio::test]
async fn a_bad_cwd_is_refused_with_its_reason_before_anything_runs() {
    let fixture = Fixture::new();
    fixture.write("file", "");
    fixture.write("dir/x", "");
    symlink(&fixture.outside(), &fixture.root().join("out"));
    let sibling = fixture.root().with_file_name("root2");
    fs::create_dir_all(&sibling).expect("sibling");
    for (cwd, reason) in [
        ("missing", "does not exist"),
        ("file", "not a directory"),
        ("..", "leaves the workspace"),
        ("dir/../..", "leaves the workspace"),
        ("out", "outside the workspace"),
        (".git", "git metadata"),
        (
            fixture.outside().to_str().expect("utf-8"),
            "outside the project",
        ),
        (sibling.to_str().expect("utf-8"), "outside the project"),
    ] {
        let args = command("touch ran", cwd);
        let refused = fixture.prepare("run_command", &args).await;
        let text = refused.expect_err(cwd);
        assert!(text.starts_with("cwd: ") && text.contains(reason), "{text}");
        // Even a call that skipped the check, or whose folder changed since, runs nothing.
        let outcome = fixture.call("run_command", &args).await;
        if cwd != ".git" {
            assert!(error_message(&outcome).starts_with("cwd: "), "{cwd}");
        }
    }
    assert!(!fixture.root().join("ran").exists());
    assert!(!fixture.outside().join("ran").exists());
    let failed = fixture.operations.ended(agent::OperationEnd::Failed);
    assert_eq!(failed, 0, "nothing may still run");
}

#[tokio::test]
async fn only_a_relative_program_is_another_one_in_a_subfolder() {
    let fixture = Fixture::new();
    fixture.write("sub/x", "");
    for (line, same) in [
        ("cargo test", true),
        ("/usr/bin/env ls", true),
        ("./build.sh --fast", false),
        ("scripts/x", false),
        ("../build.sh", false),
    ] {
        let at_root = ToolArgs::try_new(command(line, "")).expect("args");
        let argv: Vec<String> = line.split(' ').map(str::to_owned).collect();
        assert_eq!(
            subject(&fixture, "run_command", &at_root),
            PolicySubject::from_argv(argv.clone()),
            "{line}"
        );
        let below = fixture.prepare("run_command", &command(line, "sub")).await;
        let want = if same {
            PolicySubject::from_argv(argv)
        } else {
            PolicySubject::from_opaque_command(line)
        };
        let below = below.expect("prepared");
        assert_eq!(subject(&fixture, "run_command", &below), want, "{line}");
    }
    let escaping = ToolArgs::try_new(command("ls", "..")).expect("args");
    assert_eq!(
        subject(&fixture, "run_command", &escaping),
        PolicySubject::opaque()
    );
}

#[tokio::test]
async fn an_absolute_path_inside_the_project_becomes_the_relative_one() {
    let fixture = Fixture::new();
    fixture.write("src/a.txt", "old\n");
    let absolute = fixture.root().join("src/a.txt").display().to_string();
    for (name, rest) in [
        ("edit", r#","old":"old","new":"new""#),
        ("write", r#","content":"x""#),
        ("read_file", ""),
    ] {
        let given = |path: &str| format!(r#"{{"path":"{path}"{rest}}}"#);
        let prepared = fixture.prepare(name, &given(&absolute)).await.expect(name);
        let relative = ToolArgs::try_new(given("src/a.txt")).expect("args");
        assert_eq!(json(&prepared), json(&relative), "{name}");
        assert_eq!(
            subject(&fixture, name, &prepared),
            PolicySubject::from_paths(vec!["src/a.txt".to_owned()]),
            "{name}"
        );
        let same = fixture.prepare(name, relative.as_str()).await.expect(name);
        assert_eq!(same, relative, "{name}");
        let outcome = fixture.call(name, prepared.as_str()).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{name}");

        let sibling = fixture.root().with_file_name("root2").join("a.txt");
        let secret = fixture.outside().join("secret");
        for outside in [sibling, secret, "/etc/passwd".into()] {
            let args = given(outside.to_str().expect("utf-8"));
            let text = fixture.prepare(name, &args).await.expect_err(name);
            assert!(text.contains("outside the project"), "{name}: {text}");
        }
    }
    let folder = fixture.root().join("src").display().to_string();
    let args = format!(r#"{{"pattern":"x","path":"{folder}"}}"#);
    let prepared = fixture.prepare("search", &args).await.expect("search");
    assert_eq!(json(&prepared)["path"], "src");
    let found = fixture.data("search", prepared.as_str()).await;
    assert_eq!(found["matches"][0]["path"], "src/a.txt");
    let root = format!(r#"{{"path":"{}"}}"#, fixture.root().display());
    let prepared = fixture.prepare("find_files", &root).await.expect("root");
    let found = fixture.call("find_files", prepared.as_str()).await;
    assert!(found.summary().contains("src/a.txt"), "{}", found.summary());
}
