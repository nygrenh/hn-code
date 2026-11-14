//! Allow-rule text, the suggested rule, approval-race wording and `--cwd` checks.
use crate::prelude::*;

use client_state::re_exports::DeviceId;
use client_state::view::{
    Actor, AllowRule, ApprovalState, ContentView, IntentFailure, RuleMatcher, ToolEffect,
};

use super::transcript::tool_call;
use crate::approval::{format_rule, parse_rule, resolved_message, simple_argv, suggest_rule};
use crate::commands::workspace::check_cwd;

#[test]
fn remember_rules_parse_every_matcher_form() {
    let table = [
        (
            "run_command:run_process",
            AllowRule {
                tool: String::from("run_command"),
                effect: ToolEffect::RunProcess,
                matcher: RuleMatcher::Any,
            },
        ),
        (
            "*:read_workspace:*",
            AllowRule {
                tool: String::from("*"),
                effect: ToolEffect::ReadWorkspace,
                matcher: RuleMatcher::Any,
            },
        ),
        (
            "run_command:run_process:argv=cargo  test",
            AllowRule {
                tool: String::from("run_command"),
                effect: ToolEffect::RunProcess,
                matcher: RuleMatcher::ArgvPrefix(vec![String::from("cargo"), String::from("test")]),
            },
        ),
        (
            "write_file:write_workspace:glob=src/**/*.rs",
            AllowRule {
                tool: String::from("write_file"),
                effect: ToolEffect::WriteWorkspace,
                matcher: RuleMatcher::PathGlob(String::from("src/**/*.rs")),
            },
        ),
    ];
    for (text, rule) in table {
        let parsed = parse_rule(text).unwrap();
        assert_eq!(parsed, rule, "{text}");
        assert_eq!(parse_rule(&format_rule(&parsed)).unwrap(), rule, "{text}");
    }
}

#[test]
fn malformed_remember_rules_are_usage_errors() {
    for text in [
        "",
        "run_command",
        ":run_process",
        "run command:run_process",
        "run_command:teleport",
        "run_command:run_process:argv=",
        "run_command:run_process:argv=   ",
        "write_file:write_workspace:glob=",
        "run_command:run_process:regex=.*",
    ] {
        let error = parse_rule(text).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{text}");
        assert!(
            error.message().contains("malformed --remember rule"),
            "{text}"
        );
    }
}

#[test]
fn the_suggested_rule_names_the_program_of_a_command() {
    let call = tool_call(false);
    let rule = suggest_rule(&call).unwrap();
    assert_eq!(format_rule(&rule), "run_command:run_process:argv=cargo");
    let mut opaque = call.clone();
    opaque.args = ContentView::Inline(String::from("not json"));
    assert_eq!(
        suggest_rule(&opaque).unwrap().matcher,
        RuleMatcher::Any,
        "unparsable arguments match any"
    );
    let mut effectless = call;
    effectless.effects.clear();
    assert!(suggest_rule(&effectless).is_none(), "no effect, no rule");
}

fn suggested(tool: &str, effect: ToolEffect, args: &str) -> RuleMatcher {
    let mut call = tool_call(false);
    call.tool = tool.to_owned();
    call.effects = vec![effect];
    call.args = ContentView::Inline(args.to_owned());
    suggest_rule(&call).unwrap().matcher
}

#[test]
fn a_plain_command_line_suggests_its_program_as_argv_prefix() {
    for command in ["cargo test", "  cargo   test --all ", "cargo build -p a=b"] {
        assert_eq!(
            suggested(
                "run_command",
                ToolEffect::RunProcess,
                &serde_json::json!({ "command": command, "timeout": 30 }).to_string()
            ),
            RuleMatcher::ArgvPrefix(vec![String::from("cargo")]),
            "{command:?}"
        );
    }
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
        assert_eq!(
            suggested(
                "run_command",
                ToolEffect::RunProcess,
                &serde_json::json!({ "command": command }).to_string()
            ),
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
fn path_tools_suggest_their_path_as_glob() {
    for (tool, effect, args) in [
        (
            "read_file",
            ToolEffect::ReadWorkspace,
            r#"{"path":"src/lib.rs","range":{"start":1}}"#,
        ),
        (
            "edit",
            ToolEffect::WriteWorkspace,
            r#"{"path":"src/lib.rs","old":"a","new":"b"}"#,
        ),
        (
            "write",
            ToolEffect::WriteWorkspace,
            r#"{"path":"src/lib.rs","content":"x"}"#,
        ),
    ] {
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
    ] {
        assert_eq!(
            suggested(
                "write",
                ToolEffect::WriteWorkspace,
                &serde_json::json!({ "path": path, "content": "x" }).to_string()
            ),
            RuleMatcher::Any,
            "{path:?}"
        );
    }
    assert_eq!(
        suggested(
            "search",
            ToolEffect::ReadWorkspace,
            r#"{"pattern":"fn main","path_glob":"src/**"}"#
        ),
        RuleMatcher::Any,
        "search names no single path"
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
    ] {
        assert_eq!(simple_argv(line), None, "{line:?}");
    }
}

#[test]
fn a_lost_approval_race_names_the_winner() {
    let own = DeviceId::from_bytes([1; 32]);
    let other = DeviceId::from_bytes([2; 32]);
    let by_other = resolved_message(ApprovalState::Denied, Some(Actor::Device(other)), Some(own));
    assert!(
        by_other.ends_with(&format!("denied by device {other}")),
        "{by_other}"
    );
    let by_self = resolved_message(ApprovalState::Approved, Some(Actor::Device(own)), Some(own));
    assert!(by_self.ends_with("approved by this device"), "{by_self}");
    let by_master = resolved_message(ApprovalState::TimedOut, Some(Actor::Master), Some(own));
    assert!(
        by_master.ends_with("timed_out by the master"),
        "{by_master}"
    );
    let failure = IntentFailure::ApprovalResolved {
        state: ApprovalState::CancelledByStop,
        by: Some(Actor::Device(other)),
    };
    let error = Error::intent(&failure, Some(own));
    assert_eq!(error.kind(), ErrorKind::ApprovalResolved);
    assert_eq!(Exit::of(&error.kind()), Exit::ApprovalResolved);
    assert!(error.message().contains("cancelled_by_stop"), "{error:?}");
}

#[test]
fn exec_cwd_must_stay_relative_to_the_worktree() {
    for ok in ["", ".", "crates", "crates/cli", "./a/b"] {
        assert!(check_cwd(ok).is_ok(), "{ok}");
    }
    for bad in ["/", "/etc", "\\share", "..", "../x", "a/../../b", "a\0b"] {
        let error = check_cwd(bad).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{bad:?}");
    }
}
