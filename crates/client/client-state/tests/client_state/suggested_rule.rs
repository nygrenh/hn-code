//! The allow-rule approve-and-remember offers, shared by the CLI and the GUI.

use event_records::re_exports::BlobDigest;
use hn_code_client_state::re_exports::Timestamp;
use hn_code_client_state::view::{
    BlobRefView, ContentView, PolicyDecision, RuleMatcher, ToolCallState, ToolCallView, ToolEffect,
    simple_argv,
};
use id_base::ToolCallId;

fn call(tool: &str, effects: Vec<ToolEffect>, args: &str) -> ToolCallView {
    ToolCallView {
        id: ToolCallId::from_bytes([7; 16]),
        round: 1,
        ordinal: 1,
        tool: tool.to_owned(),
        effects,
        args: ContentView::Inline(args.to_owned()),
        decision: PolicyDecision::NeedsApproval,
        matched_rule: None,
        requested_at: Timestamp::UNIX_EPOCH,
        approval: None,
        state: ToolCallState::Requested,
    }
}

fn suggested(tool: &str, effect: ToolEffect, args: &str) -> RuleMatcher {
    call(tool, vec![effect], args)
        .suggested_rule()
        .unwrap()
        .matcher
}

#[test]
fn a_plain_command_line_suggests_its_program_as_argv_prefix() {
    for command in ["cargo test", "  cargo   test --all ", "cargo build -p a=b"] {
        let args = serde_json::json!({ "command": command, "timeout": 30 }).to_string();
        assert_eq!(
            suggested("run_command", ToolEffect::RunProcess, &args),
            RuleMatcher::ArgvPrefix(vec![String::from("cargo")]),
            "{command:?}"
        );
    }
    let rule = call(
        "run_command",
        vec![ToolEffect::ReadWorkspace, ToolEffect::RunProcess],
        r#"{"command":"cargo test"}"#,
    )
    .suggested_rule()
    .unwrap();
    assert_eq!(rule.tool, "run_command");
    assert_eq!(
        rule.effect,
        ToolEffect::RunProcess,
        "the most consequential effect"
    );
}

#[test]
fn shell_syntax_or_a_leading_assignment_suggests_any() {
    for command in [
        "cargo test && rm -rf x",
        "A=1 cargo test",
        "ls *",
        "echo \"x\"",
        "cat <in",
        "ls\nrm x",
        "   ",
    ] {
        let args = serde_json::json!({ "command": command }).to_string();
        assert_eq!(
            suggested("run_command", ToolEffect::RunProcess, &args),
            RuleMatcher::Any,
            "{command:?}"
        );
    }
    assert_eq!(
        suggested(
            "run_command",
            ToolEffect::RunProcess,
            r#"{"argv":["cargo"]}"#
        ),
        RuleMatcher::Any,
        "an argv field is not how run_command takes its command"
    );
}

#[test]
fn path_tools_suggest_their_path_as_glob_only_when_it_is_plain() {
    for (tool, effect, args) in [(
        "edit",
        ToolEffect::WriteWorkspace,
        r#"{"path":"src/lib.rs","old":"a","new":"b"}"#,
    )] {
        assert_eq!(
            suggested(tool, effect, args),
            RuleMatcher::PathGlob(String::from("src/lib.rs")),
            "{tool}"
        );
    }
    for path in [
        "",
        "/etc/passwd",
        "../x",
        "./src/lib.rs",
        "src/*.rs",
        "a//b",
        "a\\b",
    ] {
        let args = serde_json::json!({ "path": path, "content": "x" }).to_string();
        assert_eq!(
            suggested("write", ToolEffect::WriteWorkspace, &args),
            RuleMatcher::Any,
            "{path:?}"
        );
    }
}

#[test]
fn reads_and_network_never_suggest_a_rule_that_could_do_nothing() {
    for effect in [ToolEffect::ReadWorkspace, ToolEffect::Network] {
        assert!(
            call("read_file", vec![effect], r#"{"path":"a"}"#)
                .suggested_rule()
                .is_none(),
            "{effect:?}"
        );
    }
}

#[test]
fn unreadable_or_blob_arguments_and_unknown_effects_degrade_safely() {
    assert_eq!(
        suggested("run_command", ToolEffect::RunProcess, "not json"),
        RuleMatcher::Any
    );
    assert_eq!(
        suggested("run_command", ToolEffect::RunProcess, r#"{"command":7}"#),
        RuleMatcher::Any,
        "a non-string command"
    );
    let mut blob = call("run_command", vec![ToolEffect::RunProcess], "");
    blob.args = ContentView::Blob {
        blob: BlobRefView {
            digest: BlobDigest::of(b"{}"),
            size: 2,
            media_type: String::from("application/json"),
        },
        preview: String::from(r#"{"command":"cargo test"}"#),
    };
    assert_eq!(
        blob.suggested_rule().unwrap().matcher,
        RuleMatcher::Any,
        "a preview is never trusted as the arguments"
    );
    assert!(
        call("run_command", vec![], "{}").suggested_rule().is_none(),
        "no effect, no rule"
    );
    assert!(
        call("x", vec![ToolEffect::Unknown(99)], "{}")
            .suggested_rule()
            .is_none(),
        "an unknown effect is never offered"
    );
}

/// The same cases as tools-workspace's `simple_argv_splits_only_plain_lines`.
#[test]
fn simple_argv_matches_the_run_command_policy_subject_rule() {
    assert_eq!(
        simple_argv("  git   status --short "),
        Some(vec!["git".into(), "status".into(), "--short".into()])
    );
    assert_eq!(
        simple_argv("echo a=b"),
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
        "",
        "ls é",
    ] {
        assert_eq!(simple_argv(line), None, "{line:?}");
    }
}
