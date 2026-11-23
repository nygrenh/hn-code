//! The suggested remember rule and its editable draft.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{AllowRule, ContentView, RuleMatcher, ToolCallView, ToolEffect};

use crate::approvals::{MatcherKind, RuleDraft, simple_argv, suggest_rule};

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

fn matcher(tool: &str, effects: &[ToolEffect], args: &str) -> RuleMatcher {
    suggest_rule(&call(tool, effects, args)).unwrap().matcher
}

#[test]
fn plain_run_command_suggests_its_program_as_argv_prefix() {
    let rule = suggest_rule(&call(
        "run_command",
        &[ToolEffect::RunProcess],
        r#"{"command":"cargo test -p tau-gui"}"#,
    ))
    .unwrap();
    assert_eq!(
        rule,
        AllowRule {
            tool: "run_command".into(),
            effect: ToolEffect::RunProcess,
            matcher: RuleMatcher::ArgvPrefix(vec!["cargo".into()]),
        }
    );
}

#[test]
fn shell_syntax_or_a_leading_assignment_suggests_any_arguments() {
    let run = [ToolEffect::RunProcess];
    for command in [
        "cargo test | tee out",
        "rm -rf $HOME",
        "echo `id`",
        "A=1 cargo test",
        "   ",
    ] {
        let args = format!(r#"{{"command":"{command}"}}"#);
        assert_eq!(
            matcher("run_command", &run, &args),
            RuleMatcher::Any,
            "{command}"
        );
    }
    assert_eq!(
        simple_argv("git status -s"),
        Some(vec!["git".into(), "status".into(), "-s".into()])
    );
}

#[test]
fn plain_relative_path_suggests_a_path_glob() {
    assert_eq!(
        matcher(
            "read_file",
            &[ToolEffect::ReadWorkspace],
            r#"{"path":"src/main.rs"}"#
        ),
        RuleMatcher::PathGlob("src/main.rs".into())
    );
    assert_eq!(
        matcher(
            "edit",
            &[ToolEffect::WriteWorkspace],
            r#"{"path":"README.md"}"#
        ),
        RuleMatcher::PathGlob("README.md".into())
    );
}

#[test]
fn absolute_dotted_or_glob_paths_suggest_any_arguments() {
    let write = [ToolEffect::WriteWorkspace];
    for path in [
        "/etc/passwd",
        "../x",
        "a/./b",
        "src/*.rs",
        "a//b",
        "dir/",
        "",
    ] {
        let args = format!(r#"{{"path":"{path}"}}"#);
        assert_eq!(
            matcher("write", &write, &args),
            RuleMatcher::Any,
            "{path:?}"
        );
    }
}

#[test]
fn malformed_arguments_suggest_any_arguments() {
    assert_eq!(
        matcher("run_command", &[ToolEffect::RunProcess], "not json"),
        RuleMatcher::Any
    );
}

#[test]
fn the_most_consequential_effect_is_suggested() {
    let effects = [
        ToolEffect::ReadWorkspace,
        ToolEffect::RunProcess,
        ToolEffect::Network,
    ];
    let rule = suggest_rule(&call("tool", &effects, "{}")).unwrap();
    assert_eq!(rule.effect, ToolEffect::RunProcess);
    // A path matcher only fits a workspace effect.
    let rule = suggest_rule(&call(
        "tool",
        &[ToolEffect::Network, ToolEffect::ReadWorkspace],
        r#"{"path":"a.txt"}"#,
    ))
    .unwrap();
    assert_eq!(
        (rule.effect, rule.matcher),
        (ToolEffect::Network, RuleMatcher::Any)
    );
}

#[test]
fn a_call_without_known_effects_offers_no_rule() {
    assert!(suggest_rule(&call("tool", &[], "{}")).is_none());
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
