//! Project environments: validation and transitions.
use hn_code_catalog::{
    Actor, CaptureFailure, CapturePhase, CaptureState, CapturedFacts, CatalogEntity,
    EnvironmentConfig, EnvironmentInput, EnvironmentLabel, EnvironmentMessage, ErrorKind,
    MAX_ENVIRONMENT_INPUTS, Precondition, ProjectEnvironment, Revision, ShellName, StalePolicy,
    VariableName,
    re_exports::{EnvironmentIdentity, ProjectId, SourceIdentity, Timestamp},
};

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).expect("timestamp")
}

fn source(byte: u8) -> SourceIdentity {
    SourceIdentity::from_bytes([byte; 32])
}

fn identity(byte: u8) -> EnvironmentIdentity {
    EnvironmentIdentity::from_bytes([byte; 32])
}

fn config(inputs: &[&str]) -> EnvironmentConfig {
    let inputs = inputs
        .iter()
        .map(|path| EnvironmentInput::try_from(*path).expect("path"))
        .collect();
    EnvironmentConfig::new(ShellName::try_from("default").expect("shell"), inputs).expect("config")
}

fn facts(byte: u8) -> CapturedFacts {
    CapturedFacts {
        identity: identity(byte),
        source: source(byte),
        config: config(&["nix"]),
        commit: EnvironmentLabel::try_from("abc").expect("commit"),
        system: EnvironmentLabel::try_from("x86_64-linux").expect("system"),
        variables: vec![VariableName::try_from("PATH").expect("name")],
        at: at(5),
    }
}

fn captured(byte: u8) -> ProjectEnvironment {
    let project = ProjectId::from_bytes([1; 16]);
    let mut environment = ProjectEnvironment::new(project, config(&["nix"]), at(1));
    environment
        .begin_capture(source(byte), Actor::Master, at(2))
        .expect("begin");
    environment.finish_capture(facts(byte)).expect("finish");
    environment
}

#[test]
fn malformed_names_and_paths_are_refused() {
    for path in ["", "/etc", "../x", "a/./b", "a//b", "a\\b", "a\nb"] {
        assert!(EnvironmentInput::try_from(path).is_err(), "{path:?}");
    }
    for shell in ["", "a b", "1x", "$(x)", "a.b"] {
        assert!(ShellName::try_from(shell).is_err(), "{shell:?}");
    }
    let many = (0..=MAX_ENVIRONMENT_INPUTS)
        .map(|n| EnvironmentInput::try_from(format!("f{n}")).expect("path"))
        .collect();
    let error = EnvironmentConfig::new(ShellName::try_from("d").expect("shell"), many)
        .expect_err("too many");
    assert_eq!(
        error.kind(),
        ErrorKind::Invalid {
            field: "environment_inputs"
        }
    );
    assert_eq!(config(&["b", "a", "b"]).inputs().len(), 2);
}

#[test]
fn a_capture_is_not_active_until_its_exact_identity_is_activated() {
    let mut environment = captured(1);
    assert!(environment.active.is_none());
    let before = environment.clone();
    let error = environment
        .activate(identity(9), StalePolicy::Refuse, Actor::Master, at(6))
        .expect_err("unknown identity");
    assert_eq!(
        error.kind(),
        ErrorKind::Conflict {
            entity: CatalogEntity::Environment,
            field: "identity"
        }
    );
    assert_eq!(environment, before);
    environment
        .activate(identity(1), StalePolicy::Refuse, Actor::Master, at(6))
        .expect("activate");
    assert_eq!(environment.summary().active, Some(identity(1)));
    assert!(environment.revision > before.revision);
}

#[test]
fn a_new_capture_leaves_the_active_environment_and_both_stay_kept() {
    let mut environment = captured(1);
    environment
        .activate(identity(1), StalePolicy::Accept, Actor::Master, at(6))
        .expect("activate");
    environment
        .begin_capture(source(2), Actor::Master, at(7))
        .expect("begin");
    let blocked = environment.configure(config(&[]), at(8)).expect_err("busy");
    assert_eq!(
        blocked.kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::CaptureRunning
        }
    );
    assert!(
        environment.finish_capture(facts(3)).is_err(),
        "other source"
    );
    environment.finish_capture(facts(2)).expect("finish");
    let active = environment.active.as_ref().expect("active");
    assert_eq!(
        (active.facts.identity, active.stale),
        (identity(1), StalePolicy::Accept)
    );
    assert!(environment.identities().eq([identity(2), identity(1)]));
    environment
        .activate(identity(2), StalePolicy::Refuse, Actor::Master, at(9))
        .expect("activate");
    let active = environment.active.as_ref().expect("active");
    assert_eq!(active.stale, StalePolicy::Refuse, "never carried over");
}

#[test]
fn a_failed_capture_keeps_the_last_good_one() {
    let mut environment = captured(1);
    let message = || EnvironmentMessage::try_from("nix failed").expect("message");
    assert!(
        environment
            .fail_capture(CaptureFailure::Evaluation, message(), at(6))
            .is_err(),
        "none runs"
    );
    environment
        .begin_capture(source(2), Actor::Master, at(7))
        .expect("begin");
    environment
        .fail_capture(CaptureFailure::Evaluation, message(), at(8))
        .expect("fail");
    assert!(matches!(environment.capture, CaptureState::Failed { .. }));
    let summary = environment.summary();
    assert_eq!(summary.capture, CapturePhase::Failed);
    assert_eq!(summary.captured, Some(identity(1)));
    assert_ne!(summary.revision, Revision::MIN);
}
