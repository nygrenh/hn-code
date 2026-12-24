//! Today's work per interaction. Exact numbers so a change to them is deliberate.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;
use std::time::Instant;

use iced::advanced::widget::Id;
use iced::widget::text_editor::{Action, Edit};
use iced::widget::{operation, scrollable};
use iced::window::RedrawRequest;
use iced::{Event, mouse};

use super::{Rig, WIDTH, Work, context, cursor, frame, measured};
use crate::app::FeedbackMsg;
use crate::app::Message;
use crate::app::feedback::Window;
use crate::conversation::{INPUT_ID, LIST_ID};
use crate::demo::plan::{PLAN, Stage, planned};
use crate::demo::{OPEN_TEXT, Spec};
use crate::dock::Pane;
use crate::files::{FilesMsg, Place};
use crate::live::IntentSink;
use crate::tests::live::Recorder;
use crate::tests::render::harness::Harness;
use crate::tests::scratch::Folder;
use crate::tests::shaping;
use crate::theme::{Control, Motion};
use crate::ui::BODY_ID;
use crate::ui::Look;

pub(super) const SMALL: Spec = Spec {
    turns: 10,
    code_lines: 10,
    table_rows: 3,
    output_lines: 5,
    children: 0,
};

fn open(spec: Spec) -> (Rig, Work) {
    let mut rig = Rig::new(spec);
    let work = rig.rebuild(WIDTH);
    assert!(!work.shaped.is_empty(), "the trace sees the first frame");
    (rig, work)
}

#[test]
fn a_rebuild_constructs_only_the_turns_near_the_viewport() {
    let long = Spec { turns: 80, ..SMALL };
    let longer = Spec {
        turns: 160,
        ..SMALL
    };
    let [short, long] = [long, longer].map(|spec| {
        let (mut rig, opened) = open(spec);
        assert_eq!(opened.counts.markdown_parses, 0);
        let work = rig.rebuild(WIDTH);
        assert_eq!(work.counts.rebuilds, 1);
        assert_eq!(work.counts.markdown_parses, 0);
        assert_eq!(work.counts.prepared_misses, 0);
        work.counts.rows_built
    });
    assert_eq!(short, long);
    assert!(short < 60, "{short}");
}

#[test]
fn a_streamed_delta_parses_only_its_turn_and_not_in_the_view() {
    let (mut rig, _) = open(SMALL);
    let ((), prepare) = measured(|| rig.stream(" more"));
    // The running turn's question and open block.
    assert_eq!(prepare.counts.markdown_parses, 2);
    let work = rig.rebuild(WIDTH);
    assert_eq!(work.counts.markdown_parses, 0);
    assert_eq!(work.counts.prepared_misses, 0);
}

#[test]
fn a_stale_preparation_is_parsed_in_the_view_and_counted() {
    let (mut rig, _) = open(SMALL);
    rig.append(" néw");
    let work = rig.rebuild(WIDTH);
    assert_eq!(work.counts.prepared_misses, 2);
    assert_eq!(work.counts.markdown_parses, 2);
    let changed = format!("{OPEN_TEXT} néw");
    assert!(
        work.shaped
            .iter()
            .any(|run| changed.contains(shaping::text(run)))
    );
}

#[test]
fn prepared_and_parsed_on_the_spot_draw_the_same() {
    let pixels = |rig: &mut Rig| {
        rig.show(WIDTH, |harness| {
            frame(harness, &[]);
            let pal = context(iced::Size::new(1.0, 1.0), true, 1.0).pal;
            harness.draw(pal, cursor()).data().to_vec()
        })
    };
    let (mut rig, _) = open(SMALL);
    let prepared = pixels(&mut rig);
    Arc::make_mut(&mut rig.app.model).prepared.clear();
    rig.kept = None;
    let (parsed, work) = measured(|| pixels(&mut rig));
    assert!(work.counts.prepared_misses > 0);
    assert!(prepared == parsed, "the two paths draw different pixels");
}

#[test]
fn only_visible_panes_are_built() {
    let (mut rig, _) = open(SMALL);
    let work = rig.rebuild(WIDTH);
    assert!(rig.app.workbench.visible_count() < Pane::ALL.len());
    assert_eq!(
        work.counts.panes_built,
        rig.app.workbench.visible_count() as u64
    );
}

/// The transcript's scroll offset and whether the composer has focus.
fn transcript_state(rig: &mut Rig) -> (Option<f32>, bool) {
    rig.show(WIDTH, |harness| {
        frame(harness, &[]);
        let measure = harness.measure();
        let offset = measure.scrolling.get(&Id::new(LIST_ID)).map(|(_, v)| v.y);
        (offset, measure.focused.contains(&Id::new(INPUT_ID)))
    })
}

/// Updates the app and runs the widget operations it asks for.
fn act(rig: &mut Rig, message: Message) {
    let task = rig.app.update(message);
    rig.show(WIDTH, |harness| {
        frame(harness, &[]);
        harness.apply(task);
    });
}

/// A session scrolled off its end, with a draft in the focused composer.
fn scrolled_up() -> Rig {
    let (mut rig, _) = open(SMALL);
    act(&mut rig, Message::FocusPane(Pane::Queue));
    act(&mut rig, Message::JumpLatest);
    let up = scrollable::AbsoluteOffset { x: 0.0, y: 200.0 };
    let messages = rig.show(WIDTH, |harness| {
        // The first frame reports the end, the second a position above it.
        let mut messages = frame(harness, &[]);
        harness.apply(operation::scroll_to(LIST_ID, up));
        messages.extend(frame(harness, &[]));
        messages
    });
    for message in messages {
        rig.update(message);
    }
    act(&mut rig, Message::FocusPane(Pane::Conversation));
    rig.update(Message::Edit(Action::Edit(Edit::Insert('x'))));
    assert!(!rig.app.scroll.follow());
    rig
}

#[test]
fn a_hidden_pane_keeps_its_widget_state() {
    let mut rig = scrolled_up();
    let before = transcript_state(&mut rig);
    assert!(before.0.is_some_and(|offset| offset > 0.0), "{before:?}");
    assert!(before.1, "composer focus");

    rig.update(Message::TogglePane(Pane::Conversation));
    assert_eq!(transcript_state(&mut rig), (None, false));

    // Without the restore task: the tree alone kept it.
    rig.update(Message::TogglePane(Pane::Conversation));
    assert_eq!(transcript_state(&mut rig), before);
    assert_eq!(rig.app.input.text(), "x");
}

#[test]
fn showing_the_transcript_applies_a_scroll_position_set_while_hidden() {
    let mut rig = scrolled_up();
    act(&mut rig, Message::PaneMaximize(Pane::Queue));
    // As a session switch leaves it.
    rig.app.scroll.place(40.0);
    act(&mut rig, Message::PaneMaximize(Pane::Queue));
    assert_eq!(transcript_state(&mut rig).0, Some(40.0));
}

#[test]
fn an_unchanged_rebuild_reshapes_nothing() {
    let (mut rig, _) = open(SMALL);
    let work = rig.rebuild(WIDTH);
    assert_eq!(work.shaped, Vec::<String>::new());
    assert_eq!(work.counts.lines_reshaped, 0);
}

#[test]
fn a_wheel_tick_within_the_overscan_sends_no_message_and_shapes_nothing() {
    let (mut rig, _) = open(SMALL);
    let delta = mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 };
    let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta });
    let scrolled = |messages: &[Message]| {
        messages
            .iter()
            .filter(|message| matches!(message, Message::ChatScrolled))
            .count()
    };
    let leaving = rig.show(WIDTH, |harness| {
        frame(harness, &[]);
        frame(harness, std::slice::from_ref(&wheel))
    });
    // Leaving the end shows the Jump to latest pill.
    assert_eq!(scrolled(&leaving), 1, "{leaving:?}");
    rig.update(Message::ChatScrolled);
    rig.show(WIDTH, |harness| {
        frame(harness, &[]);
        for _ in 0..3 {
            let (messages, work) = measured(|| frame(harness, std::slice::from_ref(&wheel)));
            assert_eq!(scrolled(&messages), 0, "{messages:?}");
            assert_eq!(work.counts.rebuilds, 0);
            assert_eq!(work.shaped, Vec::<String>::new());
        }
    });
}

#[test]
fn a_typed_character_shapes_only_itself() {
    let (mut rig, _) = open(SMALL);
    let (work, _) = measured(|| {
        rig.update(Message::Edit(Action::Edit(Edit::Insert('ü'))));
        rig.rebuild(WIDTH)
    });
    assert!(
        work.shaped.iter().all(|run| run.contains('ü')),
        "{:#?}",
        work.shaped
    );
    assert_eq!(work.counts.rebuilds, 1);
    assert_eq!(work.counts.markdown_parses, 0);
}

#[test]
fn a_streamed_delta_reshapes_only_its_paragraph() {
    let (mut rig, _) = open(SMALL);
    rig.stream(" néw");
    let work = rig.rebuild(WIDTH);
    let changed = format!("{OPEN_TEXT} néw");
    assert!(!work.shaped.is_empty());
    for run in &work.shaped {
        assert!(changed.contains(shaping::text(run)), "{run}");
    }
}

#[test]
fn a_width_change_reshapes_no_line() {
    let (mut rig, _) = open(SMALL);
    let work = rig.rebuild(WIDTH - 100);
    assert_eq!(work.counts.lines_reshaped, 0);
}

#[test]
fn a_pulsing_dot_redraws_slowly_and_only_in_a_focused_window() {
    let (mut rig, _) = open(SMALL);
    let now = Instant::now();
    let slow = RedrawRequest::At(now + Motion::AMBIENT_FRAME);
    // The rig reduces motion.
    let look = |rig: &Rig| {
        let mut look = rig.app.view_ctx().look;
        look.reduce = false;
        look
    };
    let next = |look: Look| {
        let dot = look.status_dot(look.pal.accent, Control::Dot, true);
        Harness::new(dot, 40, 40).redraw_after(now)
    };
    assert_eq!(next(look(&rig)), slow);

    rig.update(Message::Feedback(FeedbackMsg::Focus(Window::Away)));
    assert_eq!(next(look(&rig)), RedrawRequest::Wait);

    rig.update(Message::Feedback(FeedbackMsg::Focus(Window::Focused)));
    let reduced = rig.app.view_ctx().look;
    assert_eq!(next(reduced), RedrawRequest::Wait);
}

#[test]
fn a_long_plan_costs_no_more_than_its_start() {
    let costs = [PLAN.repeat(4), PLAN.repeat(60)].map(|body| {
        let (mut rig, _) = open(SMALL);
        let session = rig.app.active.unwrap();
        let by = client_state::view::Actor::Master;
        let view = planned(session, Stage::Waiting, by, &body).unwrap();
        let model = Arc::make_mut(&mut rig.app.model);
        model.transcripts.insert(session, Arc::new(view));
        model.prepared = rig.preparer.prepare(model);
        rig.rebuild(WIDTH);
        let work = rig.rebuild(WIDTH);
        assert_eq!(work.counts.plan_cards, 1);
        assert_eq!(work.counts.markdown_parses, 0);
        assert_eq!(work.counts.prepared_misses, 0);
        assert!(work.shaped.is_empty(), "{:#?}", work.shaped);
        (work.counts.rows_built, work.counts.lines_reshaped)
    });
    assert_eq!(costs[0], costs[1]);
}

/// The dialog on `path` of `files`: what a rebuild, a scroll and the read rows cost.
fn files_dialog(path: &str, files: &Folder) -> [Work; 2] {
    let (mut rig, _) = open(SMALL);
    let sent = Arc::new(Recorder::default());
    rig.app.sink = Some(Arc::clone(&sent) as Arc<dyn IntentSink>);
    connect(&mut rig);
    let session = rig.app.active.unwrap();
    let place = Place::Plan(path.to_owned());
    rig.update(Message::Files(FilesMsg::Open(session, place)));
    files.serve(&mut rig.app, &sent);
    rig.rebuild(WIDTH);
    let still = rig.rebuild(WIDTH);
    assert!(still.shaped.is_empty(), "{:#?}", still.shaped);
    let messages = rig.show(WIDTH, |harness| {
        let to = scrollable::AbsoluteOffset { x: 0.0, y: 3_000.0 };
        harness.apply(operation::scroll_to(BODY_ID, to));
        frame(harness, &[])
    });
    for message in messages {
        rig.update(message);
    }
    let page = rig.app.layers.files().unwrap();
    assert!(page.viewed.offset > 2_000.0, "{:?}", page.viewed);
    [still, rig.rebuild(WIDTH)]
}

fn connect(rig: &mut Rig) {
    for master in &mut Arc::make_mut(&mut rig.app.model).masters {
        master.max_blob_chunk = Some(1 << 15);
    }
}

#[test]
fn the_files_dialog_builds_only_the_rows_near_the_view() {
    let folder = |entries: usize| {
        (0..entries).fold(Folder::default(), |files, n| {
            files.with(&format!("many/{n:04}.txt"), "x")
        })
    };
    let file = |lines: usize| Folder::default().with("log.txt", "a line of text\n".repeat(lines));
    for (path, small, large) in [
        ("many", folder(200), folder(500)),
        ("log.txt", file(1_000), file(16_000)),
    ] {
        let [small, large] = [small, large].map(|files| {
            files_dialog(path, &files).map(|work| (work.counts.file_rows, work.counts.rebuilds))
        });
        assert_eq!(small, large, "{path}");
        assert!(
            small.iter().all(|(rows, _)| (10..80).contains(rows)),
            "{small:?}"
        );
    }
}
