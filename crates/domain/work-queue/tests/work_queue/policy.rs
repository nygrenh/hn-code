//! Rules that could never change a decision are refused when the policy is built.

use hn_code_work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, Effect, PolicyRuleChange, ProfileChoice, SetPolicy,
    TimeoutChoice,
};

fn add(tool: &str, effect: Effect) -> Result<SetPolicy, hn_code_work_queue::Error> {
    let tool = AllowRuleTool::new(tool)?;
    SetPolicy::new(
        None,
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        vec![PolicyRuleChange::Add(AllowRuleSpec {
            tool: tool.clone(),
            effect,
            matcher: AllowMatcher::Any,
            environment: None,
        })],
    )
}

#[test]
fn a_read_rule_is_refused_because_reads_are_always_allowed() {
    assert!(add("*", Effect::ReadWorkspace).is_err());
    assert!(add("read_file", Effect::ReadWorkspace).is_err());
}

#[test]
fn a_wildcard_network_or_external_rule_is_refused() {
    assert!(add("*", Effect::Network).is_err());
    assert!(add("*", Effect::External).is_err());
}

#[test]
fn rules_that_can_apply_are_accepted() {
    for (tool, effect) in [
        ("*", Effect::WriteWorkspace),
        ("*", Effect::RunProcess),
        ("fetch", Effect::Network),
        ("plugin", Effect::External),
    ] {
        assert!(add(tool, effect).is_ok(), "{tool} {effect}");
    }
}
