//! Recovery identity across repeated close checkpoints.
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{DraftFailure, FailedDraft, IntentId};

use crate::app::App;
use crate::persist::UiState;

#[test]
fn retry_preserves_ids_for_identical_text_and_skips_verified_outbox_rows() {
    let model = crate::demo::model().unwrap();
    let session = model.newest().unwrap();
    let mut app = App::new(model, UiState::default(), true, None);
    let draft = |intent| FailedDraft {
        intent: IntentId::new(intent),
        text: Arc::from("Identical message\n "),
        failure: DraftFailure::Uncertain,
    };
    let first = draft(1);
    let second = draft(2);
    let first_attempt = app
        .checkpoint_recoveries([(session, &first)].into_iter(), |_, _| false)
        .unwrap();
    let first_id = first_attempt
        .workspace
        .recovered_messages
        .first()
        .unwrap()
        .id;

    // First write failed. The retry contains an additional, identical draft.
    let both = || [(session, &first), (session, &second)].into_iter();
    let retried = app.checkpoint_recoveries(both(), |_, _| false).unwrap();
    let rows = &retried.workspace.recovered_messages;
    let [first_row, second_row] = rows.as_slice() else {
        panic!("expected exactly two recovered drafts");
    };
    assert_eq!(first_row.id, first_id);
    assert_ne!(second_row.id, first_id);
    assert_eq!(first_row.text, second_row.text);
    app.accept_checkpoint(&retried);

    let checked = app
        .checkpoint_recoveries(both(), |_, candidate| candidate == first.intent)
        .unwrap();
    assert_eq!(
        checked.workspace.recovered_messages,
        std::slice::from_ref(second_row)
    );
}
