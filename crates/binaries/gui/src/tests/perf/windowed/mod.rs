//! The windowed transcript in a window: nothing jumps, and rows outside it stay reachable.
#![expect(unused_imports, reason = "convention prelude import")]
#![expect(clippy::indexing_slicing, reason = "test assertions")]
use crate::prelude::*;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use client_state::re_exports::TurnId;
use client_state::view::{BlockState, TranscriptEntry};
use iced::advanced::widget::Id;
use iced::{Event, Point, Rectangle, mouse, window};

use super::{Rig, WIDTH, cursor, measured};
use crate::app::{Layer, Message};
use crate::conversation::keys::{RowId, RowKey};
use crate::conversation::{LIST_ID, tool};
use crate::demo::Spec;
use crate::live::prepare::Preparer;
use crate::projects::CatalogMsg;
use crate::tests::render::harness::{Harness, context};

const SPEC: Spec = Spec {
    turns: 40,
    code_lines: 10,
    table_rows: 3,
    output_lines: 30,
    children: 0,
};

/// What the transcript shows.
struct Seen {
    viewport: Rectangle,
    offset: f32,
    /// Built turns, at their place on screen.
    turns: Vec<(TurnId, Rectangle)>,
}

impl Seen {
    fn on_screen(&self) -> Vec<(TurnId, Rectangle)> {
        self.turns
            .iter()
            .filter(|(_, turn)| {
                turn.y + turn.height > self.viewport.y
                    && turn.y < self.viewport.y + self.viewport.height
            })
            .copied()
            .collect()
    }

    fn top(&self, turn: TurnId) -> Option<f32> {
        self.turns
            .iter()
            .find(|(id, _)| *id == turn)
            .map(|(_, bounds)| bounds.y)
    }

    fn first(&self) -> (TurnId, Rectangle) {
        self.on_screen()[0]
    }

    /// Whether the end of the last built turn is still below the viewport.
    fn below_end(&self) -> bool {
        self.turns
            .iter()
            .map(|(_, turn)| turn.y + turn.height)
            .fold(f32::MIN, f32::max)
            > self.viewport.y + self.viewport.height
    }

    /// The built turns on screen leave no hole in the viewport.
    fn assert_covered(&self) {
        let turns = self.on_screen();
        for pair in turns.windows(2) {
            let gap = pair[1].1.y - (pair[0].1.y + pair[0].1.height);
            assert!(gap < 40.0, "a hole of {gap} px");
        }
        let first = turns.first().expect("a turn on screen").1;
        assert!(first.y <= self.viewport.y + 40.0 || self.offset == 0.0);
    }
}

/// Gives a second session the same transcript, to switch to and from.
fn twin(rig: &mut Rig) {
    let session = rig.app.active.expect("stress session");
    let other = rig
        .app
        .model
        .list
        .sessions
        .iter()
        .find(|row| row.id != session);
    let other = other.expect("a second session").id;
    let model = Arc::make_mut(&mut rig.app.model);
    let mut view = (*model.transcripts[&session]).clone();
    view.session = other;
    model.transcripts.insert(other, Arc::new(view));
    model.prepared = Preparer::default().prepare(model);
}

/// Long turns among short ones, so estimates are wrong by different amounts.
fn uneven(rig: &mut Rig) {
    let session = rig.app.active.expect("stress session");
    let view = Arc::make_mut(&mut rig.app.model)
        .transcripts
        .get_mut(&session)
        .expect("stress transcript");
    for (index, turn) in Arc::make_mut(view).turns.iter_mut().enumerate() {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Block(block) = entry
                && let BlockState::Completed {
                    content: client_state::view::ContentView::Inline(text),
                    ..
                } = &mut block.state
            {
                let more = "Une phrase assez longue pour passer à la ligne ici. ";
                text.push_str(&format!("\n\n{}", more.repeat(index % 7 * 12)));
            }
        }
    }
    let model = Arc::make_mut(&mut rig.app.model);
    model.prepared = Preparer::default().prepare(model);
}

fn rig(spec: Spec) -> Rig {
    let mut rig = Rig::new(spec);
    uneven(&mut rig);
    settle(&mut rig, WIDTH, &[]);
    rig
}

fn ids(rig: &Rig) -> Vec<TurnId> {
    let session = rig.app.active.expect("session");
    let view = rig.app.model.transcript(session).expect("transcript");
    view.active_turns().map(|turn| turn.id).collect()
}

/// Delivers `events` and a redraw, and records the drawing without rasterizing it.
fn frame(harness: &mut Harness<'_>, events: &[Event]) -> Vec<Message> {
    let mut all = events.to_vec();
    let redraw = window::Event::RedrawRequested(std::time::Instant::now());
    all.push(Event::Window(redraw));
    let messages = harness.send(&all, cursor());
    harness.record_frame(context(iced::Size::new(1.0, 1.0), true, 1.0).pal, cursor());
    messages
}

/// A frame as iced runs it: widget messages rebuild the view before it is drawn, at
/// most three times.
fn settle(rig: &mut Rig, width: u16, events: &[Event]) -> Seen {
    let mut events = events.to_vec();
    for _ in 0..3 {
        let sent = rig.show(width, |harness| frame(harness, &events));
        events.clear();
        let due = !sent.is_empty();
        for message in sent {
            rig.update(message);
        }
        if !due {
            return look(rig, width);
        }
    }
    let sent = rig.show(width, |harness| frame(harness, &[]));
    assert!(
        !sent.iter().any(|m| matches!(m, Message::ChatScrolled)),
        "the window did not settle"
    );
    look(rig, width)
}

fn look(rig: &mut Rig, width: u16) -> Seen {
    rig.show(width, see)
}

fn see(harness: &mut Harness<'_>) -> Seen {
    let measure = harness.measure();
    let (viewport, translation) = measure.scrolling[&Id::new(LIST_ID)];
    let turns = measure
        .turns
        .iter()
        .map(|(id, bounds)| (*id, *bounds - translation))
        .collect();
    Seen {
        viewport,
        offset: translation.y,
        turns,
    }
}

fn wheel(lines: f32) -> Event {
    Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: lines },
    })
}

/// Every turn built both before and after moved by `by`.
fn assert_moved(before: &Seen, after: &Seen, by: f32) {
    let mut shared = 0;
    for (turn, bounds) in before.on_screen() {
        if let Some(top) = after.top(turn) {
            shared += 1;
            assert!(
                (top - bounds.y - by).abs() <= 1.0,
                "jumped by {} instead of {by}",
                top - bounds.y
            );
        }
    }
    assert!(shared > 0, "nothing to compare");
}

/// Scrolls `lines` at a time to the edge, rebuilding the view only when a widget asks,
/// as a window does; returns the ticks and the views built.
fn scroll_through(rig: &mut Rig, lines: f32) -> (usize, usize) {
    settle(rig, WIDTH, &[]);
    let (mut ticks, mut views) = (0, 0);
    while ticks < 2_000 {
        let (last, sent, edge) = rig.show(WIDTH, |harness| {
            frame(harness, &[]);
            let mut before = see(harness);
            loop {
                let sent = frame(harness, &[wheel(lines)]);
                let after = see(harness);
                if (after.offset - before.offset).abs() < 0.5 {
                    return (after, sent, true);
                }
                ticks += 1;
                // The first and last step may stop short at an end.
                if after.offset > 0.0 && (lines > 0.0 || after.below_end()) {
                    assert_moved(&before, &after, lines * 60.0);
                }
                before = after;
                if !sent.is_empty() || ticks >= 2_000 {
                    return (before, sent, false);
                }
                before.assert_covered();
            }
        });
        if edge {
            return (ticks, views);
        }
        views += 1;
        for message in sent {
            rig.update(message);
        }
        let rebuilt = settle(rig, WIDTH, &[]);
        rebuilt.assert_covered();
        assert_moved(&last, &rebuilt, 0.0);
    }
    panic!("never reached the edge");
}

#[test]
fn scrolling_up_and_down_the_whole_history_never_jumps() {
    let mut rig = rig(SPEC);
    assert!(rig.app.scroll.follow());
    let (ticks, views) = scroll_through(&mut rig, 1.0);
    assert!(ticks > 100 && views * 3 < ticks, "{views} views in {ticks}");
    assert!(!rig.app.scroll.follow());
    assert_eq!(settle(&mut rig, WIDTH, &[]).first().0, ids(&rig)[0]);
    scroll_through(&mut rig, -3.0);
    assert!(rig.app.scroll.follow());
    // Again over measured turns, in steps near the viewport's height.
    scroll_through(&mut rig, 8.0);
}

#[test]
fn the_end_stays_in_view_while_output_streams() {
    let mut rig = rig(SPEC);
    let last = ids(&rig)[39];
    let bottom = |seen: &Seen| {
        let (_, turn) = seen.on_screen().pop().expect("last turn");
        turn.y + turn.height
    };
    let start = settle(&mut rig, WIDTH, &[]);
    assert!(start.top(last).is_some());
    for _ in 0..8 {
        rig.stream("\n\nencore une ligne écrite");
        rig.app.scroll.stick();
        let now = settle(&mut rig, WIDTH, &[]);
        assert!((bottom(&now) - bottom(&start)).abs() <= 1.0);
    }
    assert!(rig.app.scroll.follow());
}

#[test]
fn streaming_leaves_a_scrolled_up_view_alone() {
    let mut rig = rig(SPEC);
    let up = settle(&mut rig, WIDTH, &[wheel(3.0)]);
    for _ in 0..8 {
        rig.stream("\n\nencore une ligne écrite");
        rig.app.scroll.stick();
        assert_moved(&up, &settle(&mut rig, WIDTH, &[]), 0.0);
    }
    assert!(!rig.app.scroll.follow());
}

/// Scrolled up a few pages, away from both ends.
fn in_the_middle() -> Rig {
    let mut rig = rig(SPEC);
    for _ in 0..12 {
        settle(&mut rig, WIDTH, &[wheel(7.0)]);
    }
    rig
}

#[test]
fn changing_the_width_keeps_the_turn_at_the_top() {
    let mut rig = in_the_middle();
    let start = settle(&mut rig, WIDTH, &[]);
    let place = |seen: &Seen| {
        let (turn, bounds) = seen.first();
        (turn, (seen.viewport.y - bounds.y) / bounds.height)
    };
    let (turn, share) = place(&start);
    // As an animating sidebar does, one frame per width.
    for width in (850..=WIDTH).rev().step_by(25) {
        let now = settle(&mut rig, width, &[]);
        now.assert_covered();
        let (first, at) = place(&now);
        assert_eq!(first, turn, "at {width}");
        assert!((at - share).abs() < 0.02, "{at} instead of {share}");
    }
    let back = settle(&mut rig, WIDTH, &[]);
    assert!((back.top(turn).unwrap() - start.top(turn).unwrap()).abs() <= 2.0);
}

#[test]
fn a_following_transcript_stays_at_the_end_across_widths() {
    let mut rig = rig(SPEC);
    for width in [900, 700, 1100] {
        let seen = settle(&mut rig, width, &[]);
        seen.assert_covered();
        let (turn, bounds) = seen.on_screen().pop().unwrap();
        assert_eq!(turn, ids(&rig)[39]);
        let end = seen.viewport.y + seen.viewport.height;
        let below = end - bounds.y - bounds.height;
        assert!((0.0..100.0).contains(&below), "{below}");
    }
}

#[test]
fn opening_and_closing_a_row_moves_nothing_above_it() {
    let mut rig = in_the_middle();
    let start = settle(&mut rig, WIDTH, &[]);
    let (first, _) = start.first();
    let session = rig.app.active.unwrap();
    let view = rig.app.model.transcript(session).unwrap();
    let below = start.on_screen()[1].0;
    let call = view.turn(below).unwrap().tool_calls().next().unwrap().id;
    let key = RowKey {
        session,
        row: RowId::Tool(call),
    };
    for _ in 0..2 {
        rig.update(Message::ToggleRow(key));
        let now = settle(&mut rig, WIDTH, &[]);
        assert!((now.top(first).unwrap() - start.top(first).unwrap()).abs() <= 1.0);
        assert!((now.top(below).unwrap() - start.top(below).unwrap()).abs() <= 1.0);
    }
}

#[test]
fn opening_a_row_at_the_end_keeps_the_end_in_view() {
    let mut rig = rig(SPEC);
    let session = rig.app.active.unwrap();
    let last = *ids(&rig).last().unwrap();
    settle(&mut rig, WIDTH, &[]);
    let view = rig.app.model.transcript(session).unwrap();
    let call = view
        .turn(last)
        .unwrap()
        .tool_calls()
        .next()
        .expect("a tool call in the last turn")
        .id;
    let key = RowKey {
        session,
        row: RowId::Tool(call),
    };
    for _ in 0..2 {
        rig.update(Message::ToggleRow(key));
        let seen = settle(&mut rig, WIDTH, &[]);
        seen.assert_covered();
        assert!(rig.app.scroll.follow());
        let (turn, bounds) = seen.on_screen().pop().unwrap();
        assert_eq!(turn, last);
        let below = seen.viewport.y + seen.viewport.height - bounds.y - bounds.height;
        assert!((0.0..100.0).contains(&below), "{below}");
    }
}

#[test]
fn switching_sessions_returns_to_the_same_place() {
    let mut rig = in_the_middle();
    let here = settle(&mut rig, WIDTH, &[]);
    let session = rig.app.active.unwrap();
    twin(&mut rig);
    let rows = &rig.app.model.list.sessions;
    let other = rows.iter().find(|row| row.id != session).unwrap().id;
    rig.update(Message::SelectSession(other));
    settle(&mut rig, WIDTH, &[]);
    rig.update(Message::SelectSession(session));
    // The first frame of the returned session is already in place.
    rig.show(WIDTH, |_| {});
    let back = look(&mut rig, WIDTH);
    assert_moved(&here, &back, 0.0);
    assert!(!rig.app.scroll.follow());
}

#[test]
fn jumping_to_the_latest_shows_the_end_at_once() {
    let mut rig = in_the_middle();
    rig.update(Message::JumpLatest);
    rig.show(WIDTH, |_| {});
    let seen = look(&mut rig, WIDTH);
    seen.assert_covered();
    assert_eq!(seen.on_screen().pop().unwrap().0, ids(&rig)[39]);
    assert!(rig.app.scroll.follow());
}

/// Moves keyboard focus one step and returns the turn holding it.
fn tab(rig: &mut Rig, forward: bool) -> Option<TurnId> {
    let mut step = crate::ui::focus_operation(forward);
    rig.show(WIDTH, |harness| harness.operate(&mut step));
    settle(rig, WIDTH, &[]);
    rig.app.scroll.focused_turn()
}

#[test]
fn tab_walks_through_every_turn_in_both_directions() {
    let spec = Spec { turns: 14, ..SPEC };
    for forward in [true, false] {
        // A fresh window, so each walk starts with nothing focused.
        let mut rig = rig(spec);
        let all = ids(&rig);
        let mut visited = Vec::new();
        for _ in 0..600 {
            if let Some(turn) = tab(&mut rig, forward)
                && visited.last() != Some(&turn)
            {
                // The focused control is on screen.
                assert!(
                    look(&mut rig, WIDTH)
                        .on_screen()
                        .iter()
                        .any(|(id, _)| *id == turn)
                );
                visited.push(turn);
                if visited.len() == all.len() {
                    break;
                }
            }
        }
        if !forward {
            visited.reverse();
        }
        assert_eq!(visited, all, "forward {forward}");
    }
}

#[test]
fn a_focused_row_stays_built_after_scrolling_away_from_it() {
    let mut rig = in_the_middle();
    let focused = (0..60)
        .find_map(|_| tab(&mut rig, true).filter(|turn| *turn != ids(&rig)[0]))
        .expect("focus in the transcript");
    for _ in 0..40 {
        let seen = settle(&mut rig, WIDTH, &[wheel(-9.0)]);
        assert!(seen.top(focused).is_some(), "the focused turn was dropped");
    }
    assert_eq!(rig.app.scroll.focused_turn(), Some(focused));
}

#[test]
fn an_open_resend_editor_stays_built_after_scrolling_away_from_it() {
    let mut rig = in_the_middle();
    let turn = settle(&mut rig, WIDTH, &[]).first().0;
    let session = rig.app.active.unwrap();
    // The demo has no runtime, so the layer is opened as a connected app would.
    rig.update(Message::Catalog(CatalogMsg::EditStart(session, turn)));
    assert!(matches!(rig.app.layers.inline(), Some(Layer::Resend(_))));
    for _ in 0..60 {
        let seen = settle(&mut rig, WIDTH, &[wheel(-9.0)]);
        assert!(seen.top(turn).is_some(), "the edited turn was dropped");
    }
    rig.update(Message::Catalog(CatalogMsg::EditCancel));
    assert!(settle(&mut rig, WIDTH, &[]).top(turn).is_none());
}

#[test]
fn turns_scrolled_back_into_view_keep_their_shaped_text() {
    let mut rig = rig(SPEC);
    for lines in [20.0, 20.0, -20.0, -20.0] {
        settle(&mut rig, WIDTH, &[wheel(lines)]);
    }
    let (_, work) = measured(|| {
        for lines in [20.0, 20.0, -20.0, -20.0] {
            settle(&mut rig, WIDTH, &[wheel(lines)]);
        }
    });
    assert_eq!(work.shaped, Vec::<String>::new());
}

#[test]
fn a_turn_taller_than_the_viewport_scrolls_like_any_other() {
    let spec = Spec {
        turns: 6,
        code_lines: 300,
        table_rows: 60,
        ..SPEC
    };
    let mut rig = rig(spec);
    let seen = settle(&mut rig, WIDTH, &[]);
    assert!(
        seen.on_screen()
            .iter()
            .any(|(_, t)| t.height > seen.viewport.height)
    );
    scroll_through(&mut rig, 4.0);
    scroll_through(&mut rig, -4.0);
}

#[test]
fn dragging_the_scrollbar_reaches_both_ends() {
    let mut rig = rig(SPEC);
    let seen = settle(&mut rig, WIDTH, &[]);
    let x = seen.viewport.x + seen.viewport.width - 4.0;
    let pointer = |y: f32| {
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(x, y),
        })
    };
    let drag = |rig: &mut Rig, events: &[Event], y: f32| {
        let at = mouse::Cursor::Available(Point::new(x, y));
        rig.show(WIDTH, |harness| {
            for event in events {
                let (sent, _) = harness.dispatch(event.clone(), at);
                assert!(sent.len() <= 1);
            }
        });
        rig.update(Message::ChatScrolled);
        rig.show(WIDTH, |harness| {
            let redraw = Event::Window(iced::window::Event::RedrawRequested(
                std::time::Instant::now(),
            ));
            drop(harness.dispatch(redraw, at));
        });
        rig.update(Message::ChatScrolled);
        look(rig, WIDTH)
    };
    let (top, end) = (seen.viewport.y, seen.viewport.y + seen.viewport.height);
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    drag(&mut rig, &[press], end - 1.0);
    for y in [end - 100.0, top + 200.0, top + 50.0] {
        drag(&mut rig, &[pointer(y)], y).assert_covered();
    }
    let first = drag(&mut rig, &[pointer(top)], top);
    assert_eq!(first.offset, 0.0);
    assert_eq!(first.first().0, ids(&rig)[0]);
    let last = drag(&mut rig, &[pointer(end)], end);
    assert_eq!(last.on_screen().pop().unwrap().0, ids(&rig)[39]);
    assert!(rig.app.scroll.follow());
}
