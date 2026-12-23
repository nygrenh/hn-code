//! The client consumes master-issued scopes.
use crate::tool_events::{APPROVAL, CALL, approval_requested, feed, requested, running_turn};
use event_records::{ApprovalScope, BoundedVec, Effect, EventBody, Matcher, PolicyDecision};
use hn_code_client_state::view::RuleMatcher;

#[test]
fn master_scope_is_used_even_when_preview_is_untrusted() {
    let (mut harness, sub, mut chain) = running_turn();
    let EventBody::ApprovalRequested(mut approval) = approval_requested(APPROVAL, CALL) else {
        panic!("approval")
    };
    let scope = |matcher, pattern: &str| ApprovalScope {
        effect: Effect::RunProcess,
        matcher,
        pattern: pattern.try_into().unwrap(),
    };
    approval.remember_scopes = BoundedVec::new(vec![
        scope(Matcher::Any, ""),
        scope(Matcher::ArgvPrefix, "git"),
    ])
    .unwrap();
    let events = vec![
        chain.event(requested(CALL, PolicyDecision::NeedsApproval)),
        chain.event(EventBody::ApprovalRequested(approval)),
    ];
    feed(&mut harness, sub, events);
    let view = harness.session_view();
    let (_, call) = view.tool_call(CALL).unwrap();
    assert_eq!(
        call.suggested_rule().unwrap().matcher,
        RuleMatcher::ArgvPrefix(vec!["git".to_owned()])
    );
    assert_eq!(call.remember_offers()[1].matcher, RuleMatcher::Any);
}
