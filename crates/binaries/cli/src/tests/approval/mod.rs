//! Allow-rule text, the suggested rule, approval-race wording and `--cwd` checks.
use crate::prelude::*;

use client_state::re_exports::DeviceId;
use client_state::view::{
    Actor, AllowRule, ApprovalState, ContentView, IntentFailure, RuleMatcher, ToolEffect,
};

use super::transcript::tool_call;
use crate::approval::{format_rule, parse_rule, resolved_message, suggest_rule};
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
