//! What a session's live rules let it do without asking.

use hn_code_client_state::re_exports::RuleId;
use hn_code_client_state::view::{
    Permission, RuleMatcher, SessionPermissions, SessionRuleView, ToolEffect,
};

fn rule(n: u8, tool: &str, effect: ToolEffect, matcher: RuleMatcher) -> SessionRuleView {
    SessionRuleView {
        id: RuleId::from_bytes([n; 16]),
        tool: tool.into(),
        effect,
        matcher: Some(matcher),
    }
}

#[test]
fn no_rules_means_everything_asks() {
    let got = SessionPermissions::of(&[]);
    assert_eq!(got.edit, Permission::Ask);
    assert_eq!(got.run_commands, Permission::Ask);
    assert!(!got.other_rules);
}

#[test]
fn whole_tool_rules_allow_editing_and_commands() {
    let rules = [
        rule(1, "*", ToolEffect::WriteWorkspace, RuleMatcher::Any),
        rule(2, "*", ToolEffect::RunProcess, RuleMatcher::Any),
    ];
    let got = SessionPermissions::of(&rules);
    assert_eq!(got.edit, Permission::Allow);
    assert_eq!(got.run_commands, Permission::Allow);
    assert!(!got.other_rules);
}

#[test]
fn a_narrow_rule_does_not_allow_everything_but_is_reported() {
    let rules = [rule(
        1,
        "run_command",
        ToolEffect::RunProcess,
        RuleMatcher::ArgvPrefix(vec!["cargo".into()]),
    )];
    let got = SessionPermissions::of(&rules);
    assert_eq!(got.run_commands, Permission::Ask);
    assert!(got.other_rules);
}
