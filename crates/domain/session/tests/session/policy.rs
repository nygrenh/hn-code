//! The mode × effect table, rule matching and policy changes.

use event_records::EffectSet;
use hn_code_session::{
    AllowRule, ErrorKind, IdSource, MAX_LIVE_RULES, Policy, ToolArgs, ToolDecision, ValidationRule,
    re_exports::{
        AllowMatcher, AllowRuleSpec, AllowRuleTool, ApprovalTimeout, Effect, Mode, RuleId,
        RulePattern, SetPolicy,
    },
};
use work_queue::{PolicyRuleChange, ProfileChoice, TimeoutChoice};

use crate::fixtures::{Ids, profile};

const NO_ARGS: ToolArgs<'static> = ToolArgs {
    argv: None,
    paths: &[],
    environment: None,
};

fn with_rules(rules: Vec<AllowRule>) -> Policy {
    let mut ids = Ids::default();
    let changes = rules
        .iter()
        .map(|rule| {
            PolicyRuleChange::Add(AllowRuleSpec {
                tool: rule.tool.clone(),
                effect: rule.effect,
                matcher: rule.matcher.clone(),
                environment: rule.environment,
            })
        })
        .collect();
    let change = SetPolicy::new(None, ProfileChoice::Keep, TimeoutChoice::Keep, changes).unwrap();
    let base = Policy::new(Mode::Agent, None);
    let event = base.plan_set(None, &change, &mut ids).unwrap();
    // Apply through the projector's public path by rebuilding from a harness.
    let mut harness = crate::fixtures::Harness::new();
    harness.event(event);
    harness.session.state().policy().clone()
}

fn rule(tool: &str, effect: Effect, matcher: AllowMatcher) -> AllowRule {
    AllowRule {
        id: RuleId::from_bytes([0; 16]),
        tool: AllowRuleTool::new(tool).unwrap(),
        effect,
        matcher,
        environment: None,
    }
}

fn pattern(text: &str) -> RulePattern {
    RulePattern::new(text).unwrap()
}

/// The table of S3-1 §2.10 without any rule.
#[test]
fn mode_by_effect_table_without_rules() {
    use Effect::{Delegates, External, Network, ReadWorkspace, RunProcess, WriteWorkspace};
    use Mode::{Agent, Ask, Plan};
    use ToolDecision::{AutoAllowed, NeedsApproval, NotPermitted};
    let table = [
        (Ask, ReadWorkspace, AutoAllowed),
        (Ask, WriteWorkspace, NotPermitted),
        (Ask, RunProcess, NotPermitted),
        (Ask, Network, NotPermitted),
        (Ask, External, NotPermitted),
        (Ask, Delegates, NotPermitted),
        (Plan, ReadWorkspace, AutoAllowed),
        (Plan, WriteWorkspace, NotPermitted),
        (Plan, RunProcess, NotPermitted),
        (Plan, Network, NotPermitted),
        (Plan, External, NotPermitted),
        (Plan, Delegates, NotPermitted),
        (Agent, ReadWorkspace, AutoAllowed),
        (Agent, WriteWorkspace, NeedsApproval),
        (Agent, RunProcess, NeedsApproval),
        (Agent, Network, NeedsApproval),
        (Agent, External, NeedsApproval),
        (Agent, Delegates, NotPermitted),
    ];
    assert_eq!(table.len(), Mode::ALL.len() * Effect::ALL.len());
    let policy = Policy::new(Agent, None);
    for (mode, effect, expected) in table {
        assert_eq!(
            policy.evaluate(mode, "tool", effect, &NO_ARGS),
            expected,
            "{mode} {effect}"
        );
    }
}

/// With an `Any` rule naming the tool, only Agent changes, and it changes to allowed.
#[test]
fn mode_by_effect_table_with_a_matching_rule() {
    for effect in Effect::ALL.iter().copied() {
        if matches!(effect, Effect::ReadWorkspace | Effect::Delegates) {
            continue;
        }
        let policy = with_rules(vec![rule("tool", effect, AllowMatcher::Any)]);
        let id = policy.rules().next().unwrap().id;
        for mode in Mode::ALL.iter().copied() {
            let expected = match (mode, effect) {
                (_, Effect::ReadWorkspace) => ToolDecision::AutoAllowed,
                (Mode::Agent, _) => ToolDecision::RuleAllowed(id),
                _ => ToolDecision::NotPermitted,
            };
            assert_eq!(
                policy.evaluate(mode, "tool", effect, &NO_ARGS),
                expected,
                "{mode} {effect}"
            );
        }
    }
}

#[test]
fn a_wildcard_rule_covers_writes_and_processes() {
    for effect in [Effect::WriteWorkspace, Effect::RunProcess] {
        let policy = with_rules(vec![rule("*", effect, AllowMatcher::Any)]);
        let decision = policy.evaluate(Mode::Agent, "tool", effect, &NO_ARGS);
        assert!(matches!(decision, ToolDecision::RuleAllowed(_)), "{effect}");
    }
}

/// `run_command` declares process and write effects; a command rule must be enough.
#[test]
fn a_process_rule_alone_allows_a_command_that_also_declares_a_write() {
    let effects = effects(&[
        event_records::Effect::RunProcess,
        event_records::Effect::WriteWorkspace,
    ]);
    let policy = with_rules(vec![rule(
        "run_command",
        Effect::RunProcess,
        AllowMatcher::Any,
    )]);
    assert!(matches!(
        policy.evaluate_call(Mode::Agent, "run_command", effects, &NO_ARGS),
        ToolDecision::RuleAllowed(_)
    ));
}

#[test]
fn a_write_rule_alone_does_not_allow_a_command() {
    let effects = effects(&[
        event_records::Effect::RunProcess,
        event_records::Effect::WriteWorkspace,
    ]);
    let policy = with_rules(vec![rule("*", Effect::WriteWorkspace, AllowMatcher::Any)]);
    assert_eq!(
        policy.evaluate_call(Mode::Agent, "run_command", effects, &NO_ARGS),
        ToolDecision::NeedsApproval
    );
}

#[test]
fn a_rule_covers_only_its_tool_and_effect() {
    let policy = with_rules(vec![rule(
        "edit",
        Effect::WriteWorkspace,
        AllowMatcher::Any,
    )]);
    assert_eq!(
        policy.evaluate(Mode::Agent, "write", Effect::WriteWorkspace, &NO_ARGS),
        ToolDecision::NeedsApproval
    );
    assert_eq!(
        policy.evaluate(Mode::Agent, "edit", Effect::RunProcess, &NO_ARGS),
        ToolDecision::NeedsApproval
    );
}

#[test]
fn argv_prefix_matches_whole_words_and_never_an_unsplit_command() {
    let matcher = AllowMatcher::ArgvPrefix(pattern("cargo test"));
    let policy = with_rules(vec![rule("run", Effect::RunProcess, matcher)]);
    let check = |argv: Option<&[String]>| {
        let args = ToolArgs {
            argv,
            paths: &[],
            environment: None,
        };
        matches!(
            policy.evaluate(Mode::Agent, "run", Effect::RunProcess, &args),
            ToolDecision::RuleAllowed(_)
        )
    };
    let argv = |words: &[&str]| words.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert!(check(Some(&argv(&["cargo", "test", "--all"]))));
    assert!(check(Some(&argv(&["cargo", "test"]))));
    assert!(!check(Some(&argv(&["cargo"]))));
    assert!(!check(Some(&argv(&["cargo", "testing"]))));
    assert!(!check(Some(&argv(&["sudo", "cargo", "test"]))));
    assert!(!check(None));
}

#[test]
fn path_glob_needs_every_path_to_match_within_segments() {
    let matcher = AllowMatcher::PathGlob(pattern("src/**/*.rs"));
    let policy = with_rules(vec![rule("edit", Effect::WriteWorkspace, matcher)]);
    let check = |paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
        let args = ToolArgs {
            argv: None,
            paths: &paths,
            environment: None,
        };
        matches!(
            policy.evaluate(Mode::Agent, "edit", Effect::WriteWorkspace, &args),
            ToolDecision::RuleAllowed(_)
        )
    };
    assert!(check(&["src/a.rs"]));
    assert!(check(&["src/x/y/a.rs"]));
    assert!(check(&["src/a.rs", "src/b/c.rs"]));
    assert!(!check(&["src/a.rs", "README.md"]));
    assert!(!check(&["src/a.txt"]));
    assert!(!check(&["other/a.rs"]));
    assert!(!check(&[]), "a call with no declared path does not match");
    assert!(
        !check(&["src/../../etc/a.rs"]),
        "a parent segment never matches"
    );
}

#[test]
fn a_star_stays_within_one_segment_and_question_mark_is_one_character() {
    let policy = |glob: &str| {
        with_rules(vec![rule(
            "edit",
            Effect::WriteWorkspace,
            AllowMatcher::PathGlob(pattern(glob)),
        )])
    };
    let check = |glob: &str, path: &str| {
        let paths = [path.to_owned()];
        let args = ToolArgs {
            argv: None,
            paths: &paths,
            environment: None,
        };
        matches!(
            policy(glob).evaluate(Mode::Agent, "edit", Effect::WriteWorkspace, &args),
            ToolDecision::RuleAllowed(_)
        )
    };
    assert!(check("*.rs", "a.rs"));
    assert!(!check("*.rs", "src/a.rs"));
    assert!(check("a?.rs", "ab.rs"));
    assert!(!check("a?.rs", "a.rs"));
    assert!(check("**", "any/depth/at/all"));
    assert!(check("**/a", "a"));
}

#[test]
fn a_pathological_glob_finishes_quickly() {
    let glob = format!("{}b", "*a".repeat(200));
    let matcher = AllowMatcher::PathGlob(pattern(&glob));
    let policy = with_rules(vec![rule("edit", Effect::WriteWorkspace, matcher)]);
    let paths = ["a".repeat(4000)];
    let args = ToolArgs {
        argv: None,
        paths: &paths,
        environment: None,
    };
    assert_eq!(
        policy.evaluate(Mode::Agent, "edit", Effect::WriteWorkspace, &args),
        ToolDecision::NeedsApproval
    );
}

fn effects(list: &[event_records::Effect]) -> EffectSet {
    list.iter()
        .fold(EffectSet::default(), |set, effect| set.with(*effect))
}

#[test]
fn a_call_takes_the_most_restrictive_decision_over_its_effects() {
    use event_records::Effect as Code;
    let policy = with_rules(vec![rule("run", Effect::RunProcess, AllowMatcher::Any)]);
    let id = policy.rules().next().unwrap().id;
    let call = |mode, set| policy.evaluate_call(mode, "run", set, &NO_ARGS);
    assert_eq!(
        call(Mode::Agent, effects(&[Code::ReadWorkspace])),
        ToolDecision::AutoAllowed
    );
    assert_eq!(
        call(
            Mode::Agent,
            effects(&[Code::ReadWorkspace, Code::RunProcess])
        ),
        ToolDecision::RuleAllowed(id)
    );
    assert_eq!(
        call(
            Mode::Agent,
            effects(&[Code::RunProcess, Code::WriteWorkspace])
        ),
        ToolDecision::RuleAllowed(id)
    );
    assert_eq!(
        call(Mode::Agent, effects(&[Code::RunProcess, Code::External])),
        ToolDecision::NeedsApproval
    );
    assert_eq!(
        call(
            Mode::Plan,
            effects(&[Code::ReadWorkspace, Code::RunProcess])
        ),
        ToolDecision::NotPermitted
    );
    assert_eq!(
        call(Mode::Ask, EffectSet::default()),
        ToolDecision::NotPermitted
    );
}

#[test]
fn an_unknown_effect_bit_counts_as_external() {
    let unknown = EffectSet::from_bits(1 << 20);
    let policy = Policy::new(Mode::Agent, None);
    assert_eq!(
        policy.evaluate_call(Mode::Agent, "t", unknown, &NO_ARGS),
        ToolDecision::NeedsApproval
    );
    assert_eq!(
        policy.evaluate_call(Mode::Ask, "t", unknown, &NO_ARGS),
        ToolDecision::NotPermitted
    );
    assert!(!Policy::offered(Mode::Ask, unknown));
    assert!(Policy::offered(Mode::Agent, unknown));
}

#[test]
fn the_offered_set_matches_the_table() {
    use event_records::Effect as Code;
    assert!(Policy::offered(Mode::Ask, effects(&[Code::ReadWorkspace])));
    assert!(!Policy::offered(Mode::Plan, EffectSet::default()));
    for mode in Mode::ALL {
        assert!(Policy::offered(*mode, effects(&[Code::Delegates])));
        assert_eq!(
            Policy::new(*mode, None).evaluate_call(
                *mode,
                "run_script",
                effects(&[Code::Delegates]),
                &NO_ARGS
            ),
            ToolDecision::Delegated
        );
    }
    assert!(!Policy::offered(
        Mode::Plan,
        effects(&[Code::WriteWorkspace])
    ));
    assert!(Policy::offered(Mode::Agent, effects(&[Code::External])));
}

#[test]
fn a_decision_is_a_pure_function_of_the_policy() {
    let policy = with_rules(vec![rule(
        "edit",
        Effect::WriteWorkspace,
        AllowMatcher::Any,
    )]);
    let copy = policy.clone();
    let first = policy.evaluate(Mode::Agent, "edit", Effect::WriteWorkspace, &NO_ARGS);
    assert_eq!(
        first,
        copy.evaluate(Mode::Agent, "edit", Effect::WriteWorkspace, &NO_ARGS)
    );
}

#[test]
fn applying_a_policy_mints_rule_ids_and_yields_the_resulting_scalars() {
    let mut ids = Ids::default();
    let spec = AllowRuleSpec {
        tool: AllowRuleTool::new("t").unwrap(),
        effect: Effect::RunProcess,
        matcher: AllowMatcher::Any,
        environment: None,
    };
    let timeout = ApprovalTimeout::from_millis(60_000).unwrap();
    let change = SetPolicy::new(
        Some(Mode::Plan),
        ProfileChoice::Set(profile()),
        TimeoutChoice::Set(timeout),
        vec![
            PolicyRuleChange::Add(spec.clone()),
            PolicyRuleChange::Add(spec),
        ],
    )
    .unwrap();
    let event = Policy::new(Mode::Agent, None)
        .plan_set(None, &change, &mut ids)
        .unwrap();
    assert_eq!(event.mode, Mode::Plan);
    assert_eq!(event.default_profile_id, Some(profile()));
    assert_eq!(event.approval_timeout, Some(timeout));
    assert_ne!(event.rules_added[0].id, event.rules_added[1].id);

    let keep = SetPolicy::new(None, ProfileChoice::Clear, TimeoutChoice::Keep, Vec::new()).unwrap();
    let current = Policy::new(Mode::Ask, Some(profile()));
    let event = current.plan_set(None, &keep, &mut ids).unwrap();
    assert_eq!(
        event.mode,
        Mode::Ask,
        "an absent mode keeps the current one"
    );
    assert_eq!(event.default_profile_id, None);
    assert_eq!(event.approval_timeout, None);
}

#[test]
fn removing_a_dead_rule_fails_when_planned() {
    let mut ids = Ids::default();
    let dead = ids.rule_id().unwrap();
    let change = SetPolicy::new(
        None,
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        vec![PolicyRuleChange::Remove(dead)],
    )
    .unwrap();
    let error = Policy::new(Mode::Agent, None)
        .plan_set(None, &change, &mut ids)
        .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Validation {
            rule: ValidationRule::RuleNotLive
        }
    );
    assert_eq!(MAX_LIVE_RULES, 256);
}

#[test]
fn a_prefix_pattern_without_words_matches_nothing() {
    let matcher = AllowMatcher::ArgvPrefix(pattern(" \t"));
    let policy = with_rules(vec![rule("run", Effect::RunProcess, matcher)]);
    let argv = ["rm".to_owned()];
    let args = ToolArgs {
        argv: Some(&argv),
        paths: &[],
        environment: None,
    };
    assert_eq!(
        policy.evaluate(Mode::Agent, "run", Effect::RunProcess, &args),
        ToolDecision::NeedsApproval
    );
}

proptest::proptest! {
    /// What the stored prefix allows, the full command allows by the same rule.
    #[test]
    fn a_stored_prefix_never_allows_more_than_the_full_command(
        argv in proptest::collection::vec("[ab]{1,2}", 1..14),
        wanted in proptest::collection::vec("[ab]{1,2}", 1..12),
        kept in 1_usize..9,
    ) {
        use event_records::{BoundedText, BoundedVec, ToolSubject};
        let matcher = AllowMatcher::ArgvPrefix(pattern(&wanted.join(" ")));
        let policy = with_rules(vec![rule("run", Effect::RunProcess, matcher)]);
        let effects = EffectSet::default().with(event_records::Effect::RunProcess);
        let kept = kept.min(argv.len());
        let words = argv[..kept].iter().map(|word| BoundedText::new(word.as_str()).unwrap());
        let subject = ToolSubject::Argv {
            words: BoundedVec::new(words.collect()).unwrap(),
            omitted: (argv.len() - kept) as u32,
        };
        let full = ToolArgs { argv: Some(&argv), paths: &[], environment: None, };
        let full = policy.evaluate_call(Mode::Agent, "run", effects, &full);
        let stored = policy.evaluate_subject(Mode::Agent, "run", effects, &subject, None);
        if wanted.len() <= kept {
            proptest::prop_assert_eq!(stored, full);
        } else {
            proptest::prop_assert_eq!(stored, ToolDecision::NeedsApproval);
        }
    }
}

mod environments {
    use event_records::{BoundedText, BoundedVec, ToolSubject};
    use hn_code_session::re_exports::EnvironmentIdentity;

    use super::*;

    const A: Option<EnvironmentIdentity> = Some(EnvironmentIdentity::from_bytes([1; 32]));
    const B: Option<EnvironmentIdentity> = Some(EnvironmentIdentity::from_bytes([2; 32]));

    fn command() -> EffectSet {
        EffectSet::default()
            .with(event_records::Effect::RunProcess)
            .with(event_records::Effect::WriteWorkspace)
    }

    fn bound(tool: &str, matcher: AllowMatcher, to: Option<EnvironmentIdentity>) -> AllowRule {
        AllowRule {
            environment: to,
            ..rule(tool, Effect::RunProcess, matcher)
        }
    }

    fn allowed(policy: &Policy, environment: Option<EnvironmentIdentity>) -> bool {
        let words = vec![BoundedText::new("ls").unwrap()];
        let subject = ToolSubject::Argv {
            words: BoundedVec::new(words).unwrap(),
            omitted: 0,
        };
        let decision =
            policy.evaluate_subject(Mode::Agent, "run_command", command(), &subject, environment);
        matches!(decision, ToolDecision::RuleAllowed(_))
    }

    #[test]
    fn a_process_rule_matches_only_its_exact_environment() {
        let matchers = [
            ("run_command", AllowMatcher::Any),
            ("*", AllowMatcher::Any),
            ("run_command", AllowMatcher::ArgvPrefix(pattern("ls"))),
        ];
        for (tool, matcher) in matchers {
            for given in [None, A, B] {
                let policy = with_rules(vec![bound(tool, matcher.clone(), given)]);
                for used in [None, A, B] {
                    assert_eq!(
                        allowed(&policy, used),
                        given == used,
                        "{tool} {given:?} {used:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_write_rule_does_not_carry_a_command_into_another_environment() {
        let write = rule("*", Effect::WriteWorkspace, AllowMatcher::Any);
        let policy = with_rules(vec![write, bound("*", AllowMatcher::Any, None)]);
        assert!(allowed(&policy, None));
        assert!(!allowed(&policy, A));
        let write = EffectSet::default().with(event_records::Effect::WriteWorkspace);
        let subject = ToolSubject::Other(BoundedText::default());
        assert!(matches!(
            policy.evaluate_subject(Mode::Agent, "write", write, &subject, None),
            ToolDecision::RuleAllowed(_)
        ));
    }

    #[test]
    fn only_a_process_rule_may_name_an_environment() {
        for effect in Effect::ALL.iter().copied() {
            let spec = AllowRuleSpec {
                tool: AllowRuleTool::new("run_command").unwrap(),
                effect,
                matcher: AllowMatcher::Any,
                environment: A,
            };
            assert_eq!(spec.can_apply(), effect == Effect::RunProcess, "{effect:?}");
        }
    }
}
