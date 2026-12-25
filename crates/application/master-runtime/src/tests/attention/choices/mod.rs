//! Open questions in the attention feed: once announced, and cleared by any end.
use crate::prelude::*;

use id_base::SummaryChoiceId;
use session_runtime::OpenChoice;

use super::*;

fn open(byte: u8) -> OpenChoice {
    let model = |name| session::re_exports::BoundedText::new(name).expect("fits");
    OpenChoice {
        choice_id: SummaryChoiceId::from_bytes([byte; 16]),
        old_model: model("large"),
        new_model: model("small"),
    }
}

fn with_choice(
    seen: Seen,
    status: SessionStatus,
    turn: &TurnEndNotice,
    choice: Option<&OpenChoice>,
) -> Result<Transition, Error> {
    let notices = Notices {
        last_turn: Some(turn),
        last_approval: None,
        oldest_pending: None,
        waiting_plan: None,
        open_choice: choice,
    };
    transition(seen, status, notices, now())
}

const fn asking(choice: &OpenChoice) -> SessionStatus {
    SessionStatus::AwaitingChoice(choice.choice_id)
}

#[test]
fn a_question_is_announced_once_and_names_both_models() {
    let (choice, turn) = (open(1), turn_end(TurnEnd::Completed));
    let fresh = Seen::fresh(SessionStatus::Queued);
    let asked = with_choice(fresh, asking(&choice), &turn, Some(&choice)).expect("asked");
    assert_eq!(
        stored(&asked, 1).kind,
        AttentionKind::AwaitingChoice {
            choice_id: choice.choice_id,
            old_model: "large".to_owned(),
            new_model: "small".to_owned(),
        }
    );
    let again = with_choice(asked.seen, asking(&choice), &turn, Some(&choice)).expect("again");
    assert_eq!(again.change, AttentionChange::Keep);
    assert_eq!(again.resolved.choice, None);
}

#[test]
fn an_answer_clears_it_once_and_the_next_question_replaces_it() {
    let (choice, turn) = (open(1), turn_end(TurnEnd::Completed));
    let fresh = Seen::fresh(SessionStatus::Queued);
    let asked = with_choice(fresh, asking(&choice), &turn, Some(&choice)).expect("asked");
    let running = SessionStatus::Running;
    let cleared = with_choice(asked.seen, running, &turn, None).expect("answered");
    assert_eq!(stored(&cleared, 2).kind, AttentionKind::None);
    assert_eq!(cleared.resolved.choice, Some(choice.choice_id));
    let after = with_choice(cleared.seen, running, &turn, None).expect("running");
    assert_eq!(after.change, AttentionChange::Keep);
    assert!(after.resolved.is_empty());

    let next = open(2);
    let replaced = with_choice(asked.seen, asking(&next), &turn, Some(&next)).expect("replaced");
    assert_eq!(replaced.resolved.choice, Some(choice.choice_id));
    assert!(matches!(
        stored(&replaced, 2).kind,
        AttentionKind::AwaitingChoice { choice_id, .. } if choice_id == next.choice_id
    ));
}

#[test]
fn a_status_without_its_question_is_an_error() {
    let (choice, turn) = (open(1), turn_end(TurnEnd::Completed));
    let fresh = Seen::fresh(SessionStatus::Queued);
    for given in [None, Some(&open(2))] {
        with_choice(fresh, asking(&choice), &turn, given).expect_err("no models to show");
    }
}
