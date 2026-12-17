//! Clipboard recovery remains available with a draft in the composer.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{DraftFailure, FailedDraft, IntentFailure, IntentId};

use super::*;

#[test]
fn a_failed_send_can_be_copied_exactly_while_offline_with_an_occupied_composer() {
    let (mut app, recorder) = super::super::connected();
    let session = app.active.expect("demo session");
    let other_master = MasterId::from_bytes([62; 32]);
    assert_ne!(session.master(), other_master);
    let same_id_on_other_master = Q::new(other_master, *session.id());
    let id = IntentId::new(1);
    // Include leading and trailing whitespace to catch accidental trimming.
    let original = format!(" {MESSAGE}\n ");
    let model = Arc::make_mut(&mut app.model);
    model.transcripts.remove(&session);
    for (target, text) in [
        (session, original.as_str()),
        (same_id_on_other_master, "other master's draft"),
    ] {
        model.test_drafts.insert(
            target,
            vec![FailedDraft {
                intent: id,
                text: Arc::from(text),
                failure: DraftFailure::Failed(IntentFailure::NotConnected),
            }],
        );
    }
    super::super::type_text(&mut app, "existing composer");
    app.sink = None;
    let composer = app.input.text();

    let mut renderer = renderer();
    let mut ui = UserInterface::build(
        crate::conversation::view(&app, app.view_ctx()),
        SIZE,
        Cache::default(),
        &mut renderer,
    );
    let mut inspect = Inspect::default();
    ui.operate(&renderer, &mut inspect);
    let copy_id = |target: Q<SessionId>| {
        Id::from(format!(
            "copy-failed-draft:{}:{}:{}",
            target.master(),
            target.id(),
            id.get()
        ))
    };
    let controls = &inspect.controls;
    assert!(
        !controls
            .iter()
            .any(|(id, _)| id.as_ref() == Some(&copy_id(same_id_on_other_master)))
    );
    let bounds = controls
        .iter()
        .find_map(|(id, bounds)| (id.as_ref() == Some(&copy_id(session))).then_some(bounds))
        .expect("enabled clipboard action for this session's recovery copy");
    let cursor = mouse::Cursor::Available(bounds.center());
    assert!(
        input(
            &mut ui,
            &mut renderer,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            cursor
        )
        .is_empty()
    );
    let messages = input(
        &mut ui,
        &mut renderer,
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        cursor,
    );
    assert!(matches!(messages.as_slice(), [Message::CopyText(text)] if **text == *original));
    drop(ui);
    for message in messages {
        drop(app.update(message));
    }
    assert_eq!(app.input.text(), composer);
    assert!(recorder.take().is_empty());
}
