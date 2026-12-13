//! Recovery of submitted text through refusal and interrupted delivery.

use hn_code_client_state::view::{
    Delivery, DraftFailure, Intent, IntentFailure, Mutation, PendingState, Target, TurnOverrides,
};
use protocol::{ClientBody, PreconditionCurrent};

use crate::common::{Harness, master, qsession};
use crate::fixtures::{precondition, request};

fn send(
    harness: &mut Harness,
    text: &str,
) -> (hn_code_client_state::view::IntentId, protocol::Corr) {
    let (id, effects) = harness.mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: text.into(),
        delivery: Delivery::NextTurn,
        overrides: TurnOverrides::default(),
    });
    (
        id,
        request(&effects, |body| matches!(body, ClientBody::EnqueueTurn(_))).0,
    )
}

#[test]
fn uncertain_and_conflicting_sends_keep_all_text_for_the_original_session() {
    let mut harness = Harness::ready();
    let (first, corr) = send(&mut harness, "first message");
    harness.reply(corr, precondition(&PreconditionCurrent::Archived));
    let target = Target::Session(qsession());
    assert!(matches!(
        harness.state.requests().outcome_for(target).unwrap().result,
        Err(IntentFailure::Conflict(_))
    ));

    let (second, _) = send(&mut harness, "second message");
    harness.transport(hn_code_client_state::TransportEvent::Closed);
    assert_eq!(
        harness.state.requests().pending_for(target).unwrap().state,
        PendingState::Uncertain
    );
    let drafts = harness
        .state
        .requests()
        .failed_drafts(qsession())
        .collect::<Vec<_>>();
    assert_eq!(drafts.len(), 2);
    assert_eq!(drafts[0].intent, first);
    assert_eq!(drafts[0].text.as_ref(), "first message");
    assert!(matches!(
        drafts[0].failure,
        DraftFailure::Failed(IntentFailure::Conflict(_))
    ));
    assert_eq!(drafts[1].intent, second);
    assert_eq!(drafts[1].text.as_ref(), "second message");
    assert_eq!(drafts[1].failure, DraftFailure::Uncertain);
    let all = harness
        .state
        .requests()
        .all_failed_drafts()
        .collect::<Vec<_>>();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].0, qsession());
    assert_eq!(all[0].1.intent, first);
    assert_eq!(all[1].0, qsession());
    assert_eq!(all[1].1.intent, second);

    let other = hn_code_client_state::view::Q::new(master(), crate::common::OTHER_SESSION);
    harness.intent(Intent::DiscardFailedDraft {
        session: other,
        draft: first,
    });
    assert_eq!(
        harness.state.requests().failed_drafts(qsession()).count(),
        2
    );
    harness.intent(Intent::DiscardFailedDraft {
        session: qsession(),
        draft: first,
    });
    let remaining = harness
        .state
        .requests()
        .failed_drafts(qsession())
        .collect::<Vec<_>>();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].intent, second);
    assert_eq!(harness.state.outbox(master()).len(), 1);
}
