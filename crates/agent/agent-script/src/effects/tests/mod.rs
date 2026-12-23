use crate::prelude::*;

use super::{CallKind, Intent, Intents, may_start};

const CALL: SourceRange = SourceRange { start: 10, end: 20 };
const GATHER: SourceRange = SourceRange { start: 0, end: 30 };

fn gathered(repeats: bool) -> CallSite {
    CallSite::Gathered {
        await_range: GATHER,
        repeats,
    }
}

fn intent(call_id: u64, site: CallSite, kind: CallKind) -> Intent {
    Intent {
        call_id,
        name: "write".to_owned(),
        args: "{}".to_owned(),
        site,
        range: CALL,
        kind,
    }
}

fn queued(intents: &mut Intents) -> Vec<u64> {
    std::iter::from_fn(|| intents.pop().map(|intent| intent.call_id)).collect()
}

#[test]
fn only_the_exact_gather_releases_its_arguments() {
    assert!(may_start(CallSite::Awaited, CALL, None));
    assert!(may_start(gathered(false), CALL, Some(GATHER)));
    assert!(!may_start(gathered(false), CALL, None));
    let wider = SourceRange { start: 0, end: 40 };
    assert!(!may_start(gathered(false), CALL, Some(wider)));
    assert!(!may_start(gathered(false), CALL, Some(CALL)));
    assert!(!may_start(CallSite::Unproven, CALL, Some(GATHER)));
    let outside = SourceRange { start: 40, end: 50 };
    assert!(!may_start(gathered(false), outside, Some(GATHER)));
}

#[test]
fn reads_start_at_once_and_effects_wait() {
    let mut intents = Intents::new(1 << 20);
    intents
        .offer(intent(0, gathered(true), CallKind::Effect))
        .unwrap();
    intents
        .offer(intent(1, CallSite::Unproven, CallKind::Read))
        .unwrap();
    intents
        .offer(intent(2, gathered(true), CallKind::Effect))
        .unwrap();
    intents
        .offer(intent(3, CallSite::Unproven, CallKind::Effect))
        .unwrap();
    assert_eq!(queued(&mut intents), [1]);
    intents.blocked(GATHER);
    assert_eq!(queued(&mut intents), [0, 2]);
    intents.blocked(GATHER);
    assert_eq!(queued(&mut intents), [0_u64; 0]);
    assert_eq!(
        intents
            .unstarted_effects()
            .map(|i| i.call_id)
            .collect::<Vec<_>>(),
        [3]
    );
}

#[test]
fn leftovers_of_an_abandoned_gather_start_nothing() {
    let mut intents = Intents::new(1 << 20);
    intents
        .offer(intent(0, gathered(false), CallKind::Effect))
        .unwrap();
    intents
        .offer(intent(1, gathered(false), CallKind::Effect))
        .unwrap();
    intents.blocked(GATHER);
    assert_eq!(queued(&mut intents), [0_u64; 0]);
    assert_eq!(intents.unstarted_effects().count(), 2);
}

#[test]
fn a_full_table_refuses_and_refills() {
    let mut intents = Intents::new(super::INTENT_OVERHEAD + 16);
    intents
        .offer(intent(0, CallSite::Awaited, CallKind::Effect))
        .unwrap();
    intents
        .offer(intent(1, CallSite::Awaited, CallKind::Effect))
        .unwrap_err();
    assert_eq!(queued(&mut intents), [0]);
    intents
        .offer(intent(2, CallSite::Awaited, CallKind::Effect))
        .unwrap();
}
