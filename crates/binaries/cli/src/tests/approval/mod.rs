//! Allow-rule text, the suggested rule's text, approval-race wording and `--cwd` checks.
use crate::prelude::*;

use client_state::re_exports::DeviceId;
use client_state::view::{
    Actor, AllowRule, ApprovalState, IntentFailure, MutationKind, PreconditionView, RpcCode,
    RpcFailure, RpcFailureDetail, RuleMatcher, ToolEffect,
};

use super::transcript::tool_call;
use crate::approval::{format_rule, parse_rule, resolved_message};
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
                environment: None,
            },
        ),
        (
            "*:write_workspace:*",
            AllowRule {
                tool: String::from("*"),
                effect: ToolEffect::WriteWorkspace,
                matcher: RuleMatcher::Any,
                environment: None,
            },
        ),
        (
            "run_command:run_process:argv=cargo  test",
            AllowRule {
                tool: String::from("run_command"),
                effect: ToolEffect::RunProcess,
                matcher: RuleMatcher::ArgvPrefix(vec![String::from("cargo"), String::from("test")]),
                environment: None,
            },
        ),
        (
            "write_file:write_workspace:glob=src/**/*.rs",
            AllowRule {
                tool: String::from("write_file"),
                effect: ToolEffect::WriteWorkspace,
                matcher: RuleMatcher::PathGlob(String::from("src/**/*.rs")),
                environment: None,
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

/// Rules that could never change a decision are refused before anything is sent.
#[test]
fn rules_that_do_nothing_are_refused_with_the_reason() {
    for (text, reason) in [
        ("read_file:read_workspace", "reads are always allowed"),
        ("*:read_workspace:*", "reads are always allowed"),
        ("*:network", "no tool uses this effect"),
        ("fetch:network", "no tool uses this effect"),
        ("*:external", "no tool uses this effect"),
    ] {
        let error = parse_rule(text).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{text}");
        assert!(
            error.message().contains(reason),
            "{text}: {}",
            error.message()
        );
    }
}

#[test]
fn the_suggested_rule_is_the_narrowest_one_the_master_offers() {
    let mut call = tool_call(false);
    let rule = call.suggested_rule().unwrap();
    assert_eq!(format_rule(&rule), "run_command:run_process:argv=cargo");
    let any = AllowRule {
        matcher: RuleMatcher::Any,
        ..rule.clone()
    };
    let offers = &mut call.approval.as_mut().unwrap().remember_scopes;
    offers.insert(0, any);
    assert_eq!(call.suggested_rule(), Some(rule));
    call.approval.as_mut().unwrap().remember_scopes.clear();
    assert_eq!(
        call.suggested_rule(),
        None,
        "nothing offered, nothing guessed"
    );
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
        by_master.ends_with("approval timed out by the master"),
        "{by_master}"
    );
    let failure = IntentFailure::ApprovalResolved {
        state: ApprovalState::CancelledByStop,
        by: Some(Actor::Device(other)),
    };
    let error = Error::intent(&failure, Some(own), None);
    assert_eq!(error.kind(), ErrorKind::ApprovalResolved);
    assert_eq!(Exit::of(&error.kind()), Exit::ApprovalResolved);
    assert!(
        error.message().contains("approval cancelled by stop"),
        "{error:?}"
    );
}

#[test]
fn a_stale_revision_hint_names_the_rebase_only_for_queue_items() {
    let stale = IntentFailure::Conflict(RpcFailure {
        code: RpcCode::PreconditionFailed,
        message: String::from("stale revision"),
        retry_after_ms: None,
        detail: RpcFailureDetail::Precondition(PreconditionView::Revision(7)),
    });
    for change in [MutationKind::UpdateProject, MutationKind::UnarchiveProject] {
        let project = Error::intent(&stale, None, Some(change));
        assert_eq!(project.kind(), ErrorKind::Conflict);
        assert!(
            project
                .message()
                .contains("the project changed and is at revision 7; rerun"),
            "{project:?}"
        );
        for word in ["--rebase", "item", "queue"] {
            assert!(!project.message().contains(word), "{word}: {project:?}");
        }
    }
    for change in [Some(MutationKind::ReplaceQueueItem), None] {
        let item = Error::intent(&stale, None, change);
        assert!(
            item.message()
                .contains("the item is at revision 7; rerun or pass --rebase"),
            "{item:?}"
        );
    }
}

#[test]
fn exec_cwd_must_stay_relative_to_the_folder() {
    for ok in ["", ".", "crates", "crates/cli", "./a/b"] {
        assert!(check_cwd(ok).is_ok(), "{ok}");
    }
    for bad in ["/", "/etc", "\\share", "..", "../x", "a/../../b", "a\0b"] {
        let error = check_cwd(bad).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{bad:?}");
    }
}
