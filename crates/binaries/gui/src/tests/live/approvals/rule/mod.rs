//! The card's suggested remember rule and its editable draft.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AllowRule, ContentView, RuleMatcher, ToolCallView, ToolEffect};

use crate::approvals::{MatcherKind, RuleDraft};

/// The demo's waiting call with other tool, effects and arguments.
fn call(tool: &str, effects: &[ToolEffect], args: &str) -> ToolCallView {
    let model = crate::demo::model().unwrap();
    let session = model.newest().unwrap();
    let view = model.transcript(session).unwrap();
    let (_, call, _) = view.pending_approvals().next().unwrap();
    let mut call = call.clone();
    call.tool = tool.into();
    call.effects = effects.to_vec();
    call.args = ContentView::Inline(args.into());
    call
}

#[test]
fn card_offers_the_shared_suggested_rule() {
    let rule = call(
        "run_command",
        &[ToolEffect::RunProcess],
        r#"{"command":"cargo test -p hn-code-gui"}"#,
    )
    .suggested_rule()
    .unwrap();
    let draft = RuleDraft::from_rule(&rule);
    assert_eq!(draft.kind, MatcherKind::ArgvPrefix);
    assert_eq!(draft.text(), Some("cargo"));
    assert!(call("tool", &[], "{}").suggested_rule().is_none());
}

#[test]
fn draft_round_trips_its_rule_and_keeps_each_matchers_text() {
    let rule = AllowRule {
        tool: "run_command".into(),
        effect: ToolEffect::RunProcess,
        matcher: RuleMatcher::ArgvPrefix(vec!["cargo".into(), "fmt".into()]),
    };
    let mut draft = RuleDraft::from_rule(&rule);
    assert_eq!(draft.rule(), Some(rule.clone()));
    assert_eq!(draft.text(), Some("cargo fmt"));
    draft.kind = MatcherKind::PathGlob;
    assert_eq!(draft.rule(), None, "a blank glob is not a rule");
    draft.set_text("src/**".into());
    draft.kind = MatcherKind::ArgvPrefix;
    assert_eq!(draft.rule(), Some(rule));
    draft.kind = MatcherKind::Any;
    assert_eq!(draft.text(), None);
    assert_eq!(draft.rule().unwrap().matcher, RuleMatcher::Any);
}
