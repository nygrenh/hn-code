//! The prepared transcript matches its turns, and views fall back when it does not.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{BlockState, ContentView, SessionView, TranscriptEntry, TurnView};

use crate::conversation::prepared::{PreparedSession, TextKey};
use crate::demo::{Spec, stress};
use crate::ui::parse_markdown;

const SPEC: Spec = Spec {
    turns: 4,
    code_lines: 3,
    table_rows: 2,
    output_lines: 2,
    children: 0,
};

/// Markdown pieces whose joins change what the whole parses to.
const PIECES: [&str; 12] = [
    "text ",
    "**",
    "`",
    "\n\n",
    "\n```\n",
    "- ",
    "> ",
    "| a | b |\n",
    "|---|---|\n",
    "# ",
    "[x](https://a.dev)",
    "é",
];

fn session() -> SessionView {
    let model = stress(SPEC).expect("stress model");
    let view = model
        .transcripts
        .values()
        .find(|view| view.turns.len() == SPEC.turns as usize)
        .expect("stress transcript");
    SessionView::clone(view)
}

/// Every text of `view` paired with its source.
fn sources(view: &SessionView) -> Vec<(&TurnView, TextKey, &str)> {
    let mut found = Vec::new();
    for turn in &view.turns {
        for entry in &turn.entries {
            let (key, content) = match entry {
                TranscriptEntry::User(m) => (TextKey::Message(m.message_id), &m.content),
                TranscriptEntry::Block(block) => match &block.state {
                    BlockState::Completed { content, .. } => (TextKey::Block(block.id), content),
                    BlockState::Open(open) => {
                        found.push((turn.as_ref(), TextKey::Block(block.id), open.text.as_str()));
                        continue;
                    }
                    BlockState::Aborted { .. } => continue,
                },
                TranscriptEntry::Tool(_) => continue,
            };
            if let ContentView::Inline(text) = content {
                found.push((turn.as_ref(), key, text.as_str()));
            }
        }
    }
    found
}

fn assert_matches(view: &SessionView, prepared: &PreparedSession) {
    for (turn, key, source) in sources(view) {
        let text = prepared
            .turn(turn)
            .and_then(|turn| turn.text(key))
            .expect("prepared text");
        assert_eq!(text.doc, parse_markdown(source), "{source:?}");
    }
}

/// Appends `piece` to every text of turn `index`, as a delta would.
fn append(view: &mut SessionView, index: usize, piece: &str) {
    for entry in &mut Arc::make_mut(&mut view.turns[index]).entries {
        match entry {
            TranscriptEntry::User(m) => {
                if let ContentView::Inline(text) = &mut m.content {
                    text.push_str(piece);
                }
            }
            TranscriptEntry::Block(block) => match &mut block.state {
                BlockState::Open(open) => open.text.push_str(piece),
                BlockState::Completed {
                    content: ContentView::Inline(text),
                    ..
                } => text.push_str(piece),
                BlockState::Completed { .. } | BlockState::Aborted { .. } => {}
            },
            TranscriptEntry::Tool(_) => {}
        }
    }
}

#[test]
fn only_a_changed_turn_is_prepared_again() {
    let mut view = session();
    let first = PreparedSession::new(&view, None);
    append(&mut view, 1, " more");
    assert!(
        first.turn(&view.turns[1]).is_none(),
        "stale entry is refused"
    );
    let second = PreparedSession::new(&view, Some(&first));
    for (index, turn) in view.turns.iter().enumerate() {
        let now = second.turn(turn).expect("prepared");
        let kept = first
            .turn(turn)
            .is_some_and(|before| std::ptr::eq(before, now));
        assert_eq!(kept, index != 1, "turn {index}");
    }
    assert_matches(&view, &second);
}

#[test]
fn a_reused_preparation_always_parses_like_a_fresh_one() {
    let mut view = session();
    let mut prepared = PreparedSession::new(&view, None);
    // A fixed linear congruential sequence: random enough and repeatable.
    let mut seed: u64 = 7;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        usize::try_from(seed >> 33).expect("31 bits") % below
    };
    for _ in 0..200 {
        let (turn, piece) = (next(view.turns.len()), PIECES[next(PIECES.len())]);
        append(&mut view, turn, piece);
        prepared = PreparedSession::new(&view, Some(&prepared));
        assert_matches(&view, &prepared);
    }
}

#[test]
fn a_plan_offers_its_files_once_the_folder_is_known_and_is_not_parsed_again() {
    let mut view = crate::demo::plan::planned(
        session().session,
        crate::demo::plan::Stage::Waiting,
        client_state::view::Actor::Master,
        "See /data/scratch/plan.md.",
    )
    .expect("a plan");
    let plan = view.plans.all[0].id;
    let unknown = PreparedSession::new(&view, None);
    assert!(unknown.plan_files(plan).is_empty());
    view.scratch_root = Some("/data/scratch".into());
    let known = PreparedSession::new(&view, Some(&unknown));
    assert_eq!(known.plan_files(plan), ["plan.md"]);
    assert!(std::ptr::eq(
        unknown.plan(plan).expect("prepared"),
        known.plan(plan).expect("prepared")
    ));
}
