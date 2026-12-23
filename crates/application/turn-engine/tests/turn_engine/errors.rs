//! The `agent::ErrorKind` to outcome mapping, as a table and through the engine.

use std::time::Duration;

use agent::ErrorKind as Kind;
use hn_code_turn_engine::{
    Disposition, Outcome, disposition, effect_from_agent, effect_set_to_record, effect_to_agent,
};
use session::{
    Policy,
    re_exports::{FailureClass, Mode},
};

use crate::{deadlines::class, fixtures::*};

fn table() -> Vec<(Kind, Disposition)> {
    let failed = |class| Disposition::Failed {
        class,
        retry_after: None,
    };
    vec![
        (Kind::Authentication, failed(FailureClass::ProviderAuth)),
        (Kind::Billing, failed(FailureClass::ProviderBilling)),
        (
            Kind::RateLimited { retry_after: None },
            failed(FailureClass::ProviderRateLimited),
        ),
        (
            Kind::InvalidRequest,
            failed(FailureClass::ProviderInvalidRequest),
        ),
        (
            Kind::ModelUnavailable,
            failed(FailureClass::ProviderModelUnavailable),
        ),
        (Kind::ContextTooLarge, failed(FailureClass::ContextTooLarge)),
        (Kind::Timeout, failed(FailureClass::ProviderTimeout)),
        (Kind::Transport, failed(FailureClass::ProviderUnavailable)),
        (Kind::Unavailable, failed(FailureClass::ProviderUnavailable)),
        (
            Kind::InvalidResponse,
            failed(FailureClass::ProviderInvalidResponse),
        ),
        (Kind::Cancelled, Disposition::Stop),
        (Kind::Workspace, failed(FailureClass::WorkspaceError)),
        (Kind::Blobs, failed(FailureClass::Internal)),
        (Kind::Internal, failed(FailureClass::Internal)),
    ]
}

#[test]
fn every_agent_error_kind_maps_to_its_class() {
    for (kind, expected) in table() {
        assert_eq!(disposition(&kind), expected, "{kind:?}");
    }
}

#[test]
fn rate_limit_keeps_the_retry_hint() {
    let hint = Some(Duration::from_secs(7));
    assert_eq!(
        disposition(&Kind::RateLimited { retry_after: hint }),
        Disposition::Failed {
            class: FailureClass::ProviderRateLimited,
            retry_after: hint
        }
    );
}

#[tokio::test(start_paused = true)]
async fn every_provider_error_kind_fails_the_turn_with_its_class() {
    for (kind, expected) in table() {
        let Disposition::Failed {
            class: expected, ..
        } = expected
        else {
            continue;
        };
        let provider = FakeProvider::new(vec![vec![Step::Fail(kind.clone())]]);
        let port = FakePort::new("hi");
        let report = run_default(&provider, Vec::new(), &port).await;
        assert_eq!(class(&report), expected, "{kind:?}");
        let Outcome::Failed { failure, .. } = &report.outcome else {
            unreachable!()
        };
        assert!(failure.source.is_some(), "the source is kept");
    }
}

#[tokio::test(start_paused = true)]
async fn the_provider_detail_reaches_the_failure_but_never_its_message() {
    let provider = FakeProvider::new(vec![vec![Step::FailWithDetail(
        Kind::ModelUnavailable,
        "0 endpoints\nmatching your data policy",
    )]]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    let Outcome::Failed { failure, .. } = &report.outcome else {
        panic!("failed")
    };
    assert_eq!(failure.class, FailureClass::ProviderModelUnavailable);
    assert_eq!(failure.message.as_str(), "provider failed");
    assert_eq!(
        failure.detail.as_ref().map(agent::ProviderDetail::as_str),
        Some("0 endpoints matching your data policy")
    );
    let plain = FakeProvider::new(vec![vec![Step::Fail(Kind::InvalidRequest)]]);
    let report = run_default(&plain, Vec::new(), &port).await;
    let Outcome::Failed { failure, .. } = &report.outcome else {
        panic!("failed")
    };
    assert!(failure.detail.is_none());
}

#[tokio::test(start_paused = true)]
async fn provider_cancelled_without_a_stop_fails_internal_not_stopped() {
    let provider = FakeProvider::new(vec![vec![Step::Fail(Kind::Cancelled)]]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::Internal);
}

#[tokio::test(start_paused = true)]
async fn rate_limited_outcome_carries_retry_after() {
    let hint = Some(Duration::from_secs(30));
    let provider = FakeProvider::new(vec![vec![Step::Fail(Kind::RateLimited {
        retry_after: hint,
    })]]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    let Outcome::Failed { failure, .. } = report.outcome else {
        panic!("failed")
    };
    assert_eq!(failure.retry_after, hint);
}

#[tokio::test(start_paused = true)]
async fn port_commit_failure_fails_the_turn_internal() {
    let provider = FakeProvider::new(vec![text_round("ok")]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        state.fail_commit =
            Some(|fact| matches!(fact, hn_code_turn_engine::TurnFact::RoundCompleted { .. }))
    });
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::Internal);
}

#[test]
fn effect_conversions_round_trip_and_keep_policy_meaning() {
    for effect in agent::Effect::ALL {
        let queue = effect_from_agent(effect);
        assert_eq!(effect_to_agent(queue), effect);
        let set = effect_set_to_record(agent::EffectSet::from(effect));
        let record = match effect {
            agent::Effect::ReadWorkspace => event_records::Effect::ReadWorkspace,
            agent::Effect::WriteWorkspace => event_records::Effect::WriteWorkspace,
            agent::Effect::RunProcess => event_records::Effect::RunProcess,
            agent::Effect::Network => event_records::Effect::Network,
            agent::Effect::External => event_records::Effect::External,
            agent::Effect::Delegates => event_records::Effect::Delegates,
        };
        assert!(set.contains(record));
        let offered_in_ask = Policy::offered(Mode::Ask, set);
        assert_eq!(
            offered_in_ask,
            matches!(
                effect,
                agent::Effect::ReadWorkspace | agent::Effect::Delegates
            )
        );
    }
}
