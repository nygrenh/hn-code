//! The `RLIMIT_NOFILE` startup check (S3-3 §8.7, D-80) with an injected limit.
use crate::prelude::*;

use super::fixtures::{Env, config, shutdown};
use crate::open_files::{NofileLimit, fit};

struct Limit(Option<u64>);

impl NofileLimit for Limit {
    fn soft_limit(&self) -> Option<u64> {
        self.0
    }
}

fn sessions(limit: Option<u64>, change: impl FnOnce(&mut crate::RuntimeConfigParts)) -> usize {
    fit(config(change), &Limit(limit))
        .expect("fits")
        .parts()
        .max_open_sessions
}

#[test]
fn a_limit_that_holds_every_session_keeps_the_configured_bound() {
    let wanted = config(|_| {}).parts().max_open_sessions;
    let exact = u64::try_from(wanted).expect("bound") * 9 + 512;
    assert_eq!(sessions(Some(exact), |_| {}), wanted);
    assert_eq!(sessions(None, |_| {}), wanted, "unlimited keeps it");
}

#[test]
fn a_low_limit_lowers_the_open_session_bound() {
    assert_eq!(sessions(Some(512 + 9 * 10 + 8), |_| {}), 10);
}

#[test]
fn the_threshold_follows_the_configured_descriptor_budget() {
    let lowered = sessions(Some(1000), |parts| {
        parts.nofile_per_session = 100;
        parts.nofile_reserved = 0;
    });
    assert_eq!(lowered, 10);
}

#[test]
fn a_limit_below_one_session_refuses_to_start() {
    let error = fit(config(|_| {}), &Limit(Some(512 + 8))).expect_err("no room");
    assert_eq!(
        error.kind(),
        ErrorKind::Invalid {
            field: "max_open_sessions"
        }
    );
}

#[test]
fn a_zero_descriptor_budget_per_session_is_invalid() {
    let mut parts = config(|_| {}).parts().clone();
    parts.nofile_per_session = 0;
    let error = crate::RuntimeConfig::try_new(parts).expect_err("invalid");
    assert_eq!(
        error.kind(),
        ErrorKind::Invalid {
            field: "nofile_per_session"
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_applies_the_lowered_bound() {
    let env = Env::new(Vec::new());
    let runtime = env
        .try_start_with_limit(config(|_| {}), &Limit(Some(512 + 9 * 3)))
        .await
        .expect("start");
    assert_eq!(runtime.shared().config.parts().max_open_sessions, 3);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_refuses_a_limit_below_one_session_before_writing() {
    let env = Env::new(Vec::new());
    let error = env
        .try_start_with_limit(config(|_| {}), &Limit(Some(100)))
        .await
        .expect_err("refused");
    assert!(matches!(error.kind(), ErrorKind::Invalid { .. }), "{error}");
    let runtime = env.start().await;
    shutdown(runtime).await;
}
