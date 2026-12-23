use crate::prelude::*;

use client_state::re_exports::{
    EnvironmentIdentity, MasterId, ProjectId, RuleId, SourceIdentity, Timestamp,
};
use client_state::view::{
    ActiveEnvironmentView, Actor, CaptureStateView, CapturedEnvironmentView, EnvironmentProblem,
    EnvironmentSourceView, EnvironmentStateView, EnvironmentStatus, IntentFailure,
    ProjectEnvironmentView, Q, RuleMatcher, SessionRuleView, SourceState, StaleSource, ToolEffect,
};

use super::{
    capture_facts, capture_state, environment_failure, environment_problem, environment_state,
    inactive_rule, inactive_rules, source_facts,
};

fn at(ms: i64) -> Timestamp {
    Timestamp::from_unix_millis(ms).unwrap()
}

fn project() -> Q<ProjectId> {
    Q::new(
        MasterId::from_bytes([1; 32]),
        ProjectId::from_bytes([2; 16]),
    )
}

fn captured(source: u8) -> CapturedEnvironmentView {
    CapturedEnvironmentView {
        identity: EnvironmentIdentity::from_bytes([7; 32]),
        source: SourceIdentity::from_bytes([source; 32]),
        shell: "default".into(),
        inputs: Vec::new(),
        commit: "0a1b".into(),
        system: "x86_64-linux".into(),
        variables: vec!["CC".into(), "PATH".into()],
        captured_at: at(0),
    }
}

fn active(status: EnvironmentStatus, stale: StaleSource) -> ProjectEnvironmentView {
    ProjectEnvironmentView {
        project: project(),
        status,
        state: Some(EnvironmentStateView {
            revision: 1,
            shell: "default".into(),
            inputs: Vec::new(),
            captured: None,
            active: Some(ActiveEnvironmentView {
                captured: captured(3),
                stale,
                activated_at: at(0),
                activated_by: Actor::Master,
            }),
            capture: CaptureStateView::Idle,
            updated_at: at(0),
        }),
    }
}

fn source(source: u8) -> EnvironmentSourceView {
    EnvironmentSourceView {
        project: project(),
        source: SourceIdentity::from_bytes([source; 32]),
        commit: "0a1b".into(),
        inputs: vec!["flake.nix".into(), "flake.lock".into(), "nix".into()],
        files: vec!["flake.nix".into()],
        files_total: 5,
        variables: vec!["PATH".into()],
    }
}

#[test]
fn a_changed_source_reads_as_stale_unless_it_was_accepted() {
    let refuse = active(EnvironmentStatus::Ready, StaleSource::Refuse);
    let label = |view: &_, now| environment_state(view, now).headline.into_owned();
    for fresh in [SourceState::Unknown, SourceState::Current] {
        assert_eq!(label(&refuse, fresh), "Commands use the captured dev shell");
    }
    let changed = SourceState::Changed;
    assert_eq!(label(&refuse, changed), "The active environment is stale");
    let accept = active(EnvironmentStatus::Ready, StaleSource::Accept);
    assert_eq!(label(&accept, changed), "Commands use an old capture");
    let gone = active(EnvironmentStatus::Unavailable, StaleSource::Refuse);
    assert_eq!(
        label(&gone, changed),
        "The active environment cannot be used"
    );
}

#[test]
fn a_failed_capture_says_why_and_keeps_the_masters_message() {
    let failed = CaptureStateView::Failed {
        problem: EnvironmentProblem::Unavailable,
        message: "nix is not installed".into(),
        at: at(0),
    };
    let wording = capture_state(&failed, |when| crate::ago(at(120_000), when)).unwrap();
    assert_eq!(
        wording.detail.as_deref(),
        Some("Nix is not available on the master, 2 minutes ago: nix is not installed")
    );
    assert_eq!(wording.next, Some(NextStep::Retry));
    assert_eq!(
        capture_state(&CaptureStateView::Idle, |_| String::new()),
        None
    );
}

#[test]
fn a_review_names_every_input_and_variable_and_counts_what_it_leaves_out() {
    let facts = source_facts(&source(3));
    let of = |name| &facts.iter().find(|(label, _)| *label == name).unwrap().1;
    assert_eq!(of("Inputs"), "flake.nix, flake.lock, nix");
    assert_eq!(of("Files"), "5 files: flake.nix and 4 more");
    assert_eq!(of("Variables it may set"), "PATH");
    assert_eq!(of("Source"), &source(3).source.to_string());
    let facts = capture_facts(&captured(3));
    assert!(facts.contains(&("Environment", captured(3).identity.to_string())));
}

#[test]
fn command_rules_of_another_environment_read_as_inactive() {
    let rule = |effect, environment| SessionRuleView {
        id: RuleId::from_bytes([1; 16]),
        tool: "run_command".into(),
        effect,
        matcher: Some(RuleMatcher::Any),
        environment,
    };
    let here = captured(3).identity;
    let bound = rule(ToolEffect::RunProcess, Some(here));
    let baseline = rule(ToolEffect::RunProcess, None);
    let edit = rule(ToolEffect::WriteWorkspace, None);
    assert_eq!(inactive_rule(&bound, Some(here)), None);
    assert_eq!(inactive_rule(&edit, Some(here)), None);
    assert!(inactive_rule(&baseline, Some(here)).is_some());
    let text = inactive_rule(&bound, None).unwrap().detail.unwrap();
    assert!(text.contains("070707070707 "), "{text}");
    let rules = [bound, baseline, edit];
    assert_eq!(
        inactive_rules(&rules, None).unwrap().detail.as_deref(),
        Some("1 rule was allowed in another environment.")
    );
    assert_eq!(inactive_rules(&rules[..1], Some(here)), None);
}

#[test]
fn every_problem_is_explained_and_a_lost_request_is_not_called_kept() {
    for code in 1..=16 {
        let wording = environment_problem(EnvironmentProblem::from_code(code));
        assert!(!wording.headline.is_empty());
        assert!(!wording.headline.ends_with('.'));
    }
    let lost = environment_failure(&IntentFailure::NotConnected, None);
    assert!(lost.detail.unwrap().starts_with("Nothing was changed"));
}
