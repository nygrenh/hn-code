use crate::prelude::*;

use agent::{FileChange, LineOp, PolicySubject, Tool, ToolArgs, ToolStatus};

use crate::{
    RunCommandTool,
    diff::file_diff,
    glob, report,
    run_command::Shell::{self, Cmd, Posix},
};

#[test]
fn error_macro_preserves_kind_and_message() {
    let error = tools_workspace_err!(InvalidArguments, "path is required");
    assert_eq!(error.kind(), ErrorKind::InvalidArguments);
    assert_eq!(error.to_string(), "path is required");
}

#[test]
fn model_facing_errors_become_outcomes_and_others_fail_the_call() {
    let outcome = report::finish(Err(tools_workspace_err!(Ambiguous, "twice"))).unwrap();
    assert_eq!(
        outcome.status(),
        &ToolStatus::Error {
            message: "twice".to_owned()
        }
    );
    let failed = report::finish(Err(tools_workspace_err!(Command, "spawn failed"))).unwrap_err();
    assert_eq!(failed.kind(), agent::ErrorKind::Process);
    let blobs = report::finish(Err(tools_workspace_err!(Blobs, "store failed"))).unwrap_err();
    assert_eq!(blobs.kind(), agent::ErrorKind::Blobs);
}

#[test]
fn glob_matches_segments_spans_and_bare_names() {
    assert!(glob::matches("*.rs", "src/deep/a.rs"));
    assert!(!glob::matches("*.rs", "src/a.rsx"));
    assert!(glob::matches("src/*.rs", "src/a.rs"));
    assert!(!glob::matches("src/*.rs", "src/deep/a.rs"));
    assert!(glob::matches("src/**/a.rs", "src/a.rs"));
    assert!(glob::matches("src/**/a.rs", "src/x/y/a.rs"));
    assert!(glob::matches("a?c", "dir/abc"));
    assert!(!glob::matches("src/?", "src/ab"));
}

#[test]
fn posix_argv_splits_only_plain_lines() {
    assert_eq!(
        Posix.argv("  git   status --short "),
        Some(vec!["git".into(), "status".into(), "--short".into()])
    );
    assert_eq!(
        Posix.argv("echo a=b"),
        Some(vec!["echo".into(), "a=b".into()])
    );
    for line in [
        "A=1 ls",
        "ls\nrm x",
        "echo \"x\"",
        "ls *",
        "echo \\x",
        "(ls)",
        "   ",
    ] {
        assert_eq!(Posix.argv(line), None, "{line:?}");
    }
}

#[test]
fn cmd_argv_is_never_derived() {
    // Plain under POSIX rules, yet cmd expands `%VAR%` and splits on `&`, `|`, `^`.
    for line in [
        "git status",
        "cargo test -p hn-code-agent",
        "echo %PATH%",
        "git status & del x",
        "dir | findstr x",
        "git ^status",
        "",
    ] {
        assert_eq!(Cmd.argv(line), None, "{line:?}");
    }
}

fn subject(shell: Shell, command: &str) -> PolicySubject {
    let tool = RunCommandTool::for_shell(shell).unwrap();
    let json = format!("{{\"command\":\"{command}\"}}");
    tool.policy_subject(&ToolArgs::try_new(&json).unwrap())
}

#[test]
fn run_command_subject_follows_the_shell() {
    assert_eq!(
        subject(Posix, "git status").argv(),
        Some(["git", "status"].map(String::from).as_slice())
    );
    for line in ["git status", "echo %PATH%"] {
        assert_eq!(subject(Cmd, line), PolicySubject::from_opaque_command(line));
    }
}

#[test]
fn run_command_description_names_the_shell() {
    let description = |shell| {
        RunCommandTool::for_shell(shell)
            .unwrap()
            .descriptor()
            .description()
            .to_owned()
    };
    let posix = description(Posix);
    assert!(posix.contains("/bin/sh -c"), "{posix}");
    assert!(!posix.contains("cmd.exe"), "{posix}");
    assert!(
        posix.contains("When installed, prefer `rg` to `grep` and `fd` to `find`:"),
        "{posix}"
    );
    let cmd = description(Cmd);
    assert!(cmd.contains("cmd.exe /D /S /C"), "{cmd}");
    assert!(cmd.contains("use cmd syntax"), "{cmd}");
    assert!(!cmd.contains("/bin/sh"), "{cmd}");
    assert!(
        cmd.contains("When installed, prefer `rg` to `findstr` and `fd` to `dir /s`:"),
        "{cmd}"
    );
    for text in [posix, cmd] {
        assert!(
            text.contains(r#"`rg -c ""` counts lines per file"#),
            "{text}"
        );
        assert!(text.contains("`fd -S +100k` finds large files"), "{text}");
        assert!(text.contains("misses code inside Rust macros"), "{text}");
        assert!(
            text.ends_with("The project's own tooling comes first."),
            "{text}"
        );
    }
    assert_eq!(Shell::HOST, if cfg!(windows) { Cmd } else { Posix });
}

#[test]
fn diff_has_one_hunk_with_context_and_line_numbers() {
    let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
    let new = "a\nb\nc\nd\nE\nf\ng\nh\n";
    let diff = file_diff("x".to_owned(), FileChange::Modified, old, new);
    let hunk = diff
        .files
        .first()
        .expect("file")
        .hunks
        .first()
        .expect("hunk");
    assert_eq!(
        (hunk.old_start, hunk.old_len, hunk.new_start, hunk.new_len),
        (2, 7, 2, 7)
    );
    let ops: Vec<LineOp> = hunk.lines.iter().map(|line| line.op).collect();
    assert_eq!(ops.iter().filter(|op| **op == LineOp::Context).count(), 6);
    assert!(
        hunk.lines
            .iter()
            .any(|l| l.op == LineOp::Insert && l.text == "E")
    );
}

#[test]
fn diff_of_a_new_file_inserts_every_line() {
    let diff = file_diff("n".to_owned(), FileChange::Added, "", "x\r\ny\n");
    let hunk = diff
        .files
        .first()
        .expect("file")
        .hunks
        .first()
        .expect("hunk");
    assert_eq!((hunk.old_start, hunk.old_len, hunk.new_len), (1, 0, 2));
    let texts: Vec<&str> = hunk.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["x", "y"]);
}

#[test]
fn identical_texts_have_no_hunks() {
    let diff = file_diff("x".to_owned(), FileChange::Modified, "a\n", "a\n");
    assert!(diff.files.first().expect("file").hunks.is_empty());
}

#[test]
fn a_cmd_line_stays_opaque_in_a_subfolder() {
    let tool = RunCommandTool::for_shell(Cmd).unwrap();
    for cwd in ["", ".", "sub"] {
        let json = format!(r#"{{"command":"build.cmd","cwd":"{cwd}"}}"#);
        assert_eq!(
            tool.policy_subject(&ToolArgs::try_new(&json).unwrap()),
            PolicySubject::from_opaque_command("build.cmd"),
            "{cwd}"
        );
    }
}
