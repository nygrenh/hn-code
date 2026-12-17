//! The Activity row and transcript share the verified interruption details.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{Effects, TurnOutcome, TurnState};

use super::*;

#[test]
fn matching_interruption_shows_effects_and_cleanup_in_activity_and_transcript() {
    let (mut app, _) = connected();
    let session = app.active.expect("demo session");
    let model = Arc::make_mut(&mut app.model);
    let project = *model.list.projects.first().expect("demo project").id.id();
    let transcript = Arc::make_mut(
        model
            .transcripts
            .get_mut(&session)
            .expect("demo transcript"),
    );
    let turn = Arc::make_mut(transcript.turns.first_mut().expect("first demo response"));
    let TurnState::Finished(finish) = &mut turn.state else {
        panic!("the first demo response is finished");
    };
    finish.outcome = TurnOutcome::Interrupted;
    finish.effects = Some(Effects::Possible);
    finish.cleanup_incomplete = true;
    model.attention.entries = vec![AttentionEntry {
        session,
        project,
        seq: 1,
        at: finish.at,
        state: AttentionState::Interrupted {
            item: turn.item_id,
            effects: Effects::Possible,
        },
        resolved: None,
    }];

    // A similarly addressed transcript on another master can report different effects.
    let other = Q::new(MasterId::from_bytes([61; 32]), *session.id());
    let mut other_transcript = transcript.clone();
    other_transcript.session = other;
    let other_turn = Arc::make_mut(other_transcript.turns.first_mut().expect("copied response"));
    let TurnState::Finished(other_finish) = &mut other_turn.state else {
        panic!("the copied response is finished");
    };
    other_finish.effects = Some(Effects::None);
    other_finish.cleanup_incomplete = false;
    model.transcripts.insert(other, Arc::new(other_transcript));

    let ctx = app.view_ctx();
    let mut renderer = renderer();
    for (element, copy) in [
        (crate::approvals::list(&app, ctx), true),
        (crate::conversation::view(&app, ctx), false),
    ] {
        let mut ui = UserInterface::build(
            element,
            Size::new(960.0, 1200.0),
            Cache::default(),
            &mut renderer,
        );
        let mut inspect = Inspect::default();
        ui.operate(&renderer, &mut inspect);
        for detail in [
            "Some actions may already have taken effect",
            "Cleanup was incomplete",
        ] {
            assert!(
                inspect.text.iter().any(|text| text.contains(detail)),
                "missing {detail}: {:?}",
                inspect.text
            );
        }
        if copy {
            let id = Id::from(format!(
                "attention-copy-details:{}:{}:1",
                session.master(),
                session.id()
            ));
            let bounds = inspect
                .controls
                .iter()
                .find_map(|(control, bounds)| (control.as_ref() == Some(&id)).then_some(bounds))
                .expect("qualified Activity copy action");
            let cursor = mouse::Cursor::Available(bounds.center());
            assert!(input(&mut ui, &mut renderer, press(), cursor).is_empty());
            let messages = input(&mut ui, &mut renderer, release(), cursor);
            let expected = "Some actions may already have taken effect. · Cleanup was incomplete.";
            assert!(
                matches!(messages.as_slice(), [Message::CopyText(text)] if &**text == expected)
            );
        }
    }
}
