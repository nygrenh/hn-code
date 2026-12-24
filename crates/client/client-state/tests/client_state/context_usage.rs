//! Context usage in the view: the latest value, and when it no longer describes the view.

use event_records::{BoundedVec, ContextRootCreated, ContextSeed, ExtList};
use hn_code_client_state::view::{SessionChange, UsageFreshness, UsageLevel, UsageWindow};
use id_base::{ContextRootId, ProfileId, TurnId};
use protocol::{
    ContextUsagePush, ContextUsageW, ServerBody, SessionEvents, SubId, SummaryHoldW,
    TokenBasisCode, UsageLevelCode, UsagePartsW, UsageWindowW, WindowSourceCode,
};

use crate::common::{Chain, Harness, SESSION, master, session_changes, turn_started};

const TURN: TurnId = TurnId::from_bytes([50; 16]);
const NEXT: TurnId = TurnId::from_bytes([51; 16]);
const ROOT: ContextRootId = ContextRootId::from_bytes([52; 16]);

pub(crate) fn usage(leaf: Option<TurnId>, root: Option<ContextRootId>) -> ContextUsageW {
    ContextUsageW {
        window: UsageWindowW::Known {
            tokens: 200_000,
            source: WindowSourceCode::CATALOGUE,
            used_percent: 41,
            summary_percent: 84,
        },
        used: 82_000,
        basis: TokenBasisCode::REPORTED,
        reply_reserve: 16_000,
        summary_reserve: 16_000,
        hold: SummaryHoldW::None,
        summary_at: 168_000,
        until_summary: 86_000,
        level: UsageLevelCode::PLENTY,
        cached: None,
        parts: UsagePartsW {
            instructions: 2_000,
            root: 0,
            conversation: 80_000,
            latest_results: 0,
        },
        reads_from_turn_id: leaf,
        head_seq: 2,
        leaf_turn_id: leaf,
        context_root_id: root,
        profile_id: ProfileId::from_bytes([53; 16]),
        model: String::from("gpt"),
    }
}

fn push(harness: &mut Harness, sub: SubId, usage: ContextUsageW) {
    let body = ServerBody::ContextUsagePush(ContextUsagePush { usage });
    let effects = harness.push(sub, body);
    assert_eq!(session_changes(&effects), [&SessionChange::ContextUsage]);
}

fn freshness(harness: &Harness) -> UsageFreshness {
    harness.session_view().context_usage().unwrap().1
}

#[test]
fn a_value_is_stale_once_its_leaf_or_root_is_not_the_views() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let mut feed = |harness: &mut Harness, event: &dyn Fn(&mut Chain) -> protocol::WireEvent| {
        let events = vec![event(&mut chain)];
        harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
    };
    feed(&mut harness, &|chain| chain.genesis(master()));
    assert!(harness.session_view().context_usage().is_none());
    push(&mut harness, sub, usage(None, None));
    assert_eq!(freshness(&harness), UsageFreshness::Current);
    let view = harness.session_view();
    assert_eq!(view.context_usage().unwrap().0.reads_from, None);

    feed(&mut harness, &|chain| {
        chain.event(turn_started(TURN, None, None))
    });
    assert_eq!(freshness(&harness), UsageFreshness::Stale, "another leaf");
    push(&mut harness, sub, usage(Some(TURN), None));
    assert_eq!(freshness(&harness), UsageFreshness::Current);
    let view = harness.session_view();
    assert_eq!(view.context_usage().unwrap().0.reads_from, Some(TURN));

    feed(&mut harness, &|chain| {
        chain.event(
            ContextRootCreated {
                root_id: ROOT,
                previous_root_id: None,
                at_turn_id: TURN,
                before_round: None,
                anchor_turn_id: TURN,
                anchor_round: None,
                seed: ContextSeed::Plan,
                plan_id: None,
                kept_messages: BoundedVec::default(),
                ext: ExtList::empty(),
            }
            .into(),
        )
    });
    assert_eq!(freshness(&harness), UsageFreshness::Stale, "another root");
    push(&mut harness, sub, usage(Some(TURN), Some(ROOT)));
    assert_eq!(freshness(&harness), UsageFreshness::Current);

    // A value may overtake the event it was measured after.
    push(&mut harness, sub, usage(Some(NEXT), None));
    assert_eq!(freshness(&harness), UsageFreshness::Stale);
    feed(&mut harness, &|chain| {
        chain.event(turn_started(NEXT, Some(TURN), None))
    });
    assert_eq!(freshness(&harness), UsageFreshness::Current);
}

#[test]
fn the_masters_percentages_are_shown_as_received_and_an_unknown_window_has_none() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    push(&mut harness, sub, usage(None, None));
    let view = harness.session_view();
    let (shown, _) = view.context_usage().unwrap();
    assert!(matches!(
        shown.window,
        UsageWindow::Known {
            used_percent: 41,
            summary_percent: 84,
            ..
        }
    ));
    let mut later = usage(None, None);
    later.window = UsageWindowW::Unknown { assumed: 32_000 };
    later.level = UsageLevelCode::new(99);
    push(&mut harness, sub, later);
    let view = harness.session_view();
    let (shown, _) = view.context_usage().unwrap();
    assert_eq!(shown.window, UsageWindow::Unknown { assumed: 32_000 });
    assert_eq!(shown.level, UsageLevel::Unknown(99));
}
