//! Every state of a plan and of the used space, drawn wide and narrow in both themes.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::DeviceId;
use client_state::view::{
    ActionOutcome, Actor, ContextUsage, IntentFailure, IntentId, MutationKind, PendingState,
    PendingView, PlanOutcome, PlanRefusal, PlanStart, SessionView, UsageLevel, UsageWindow,
};
use iced::Rectangle;

use crate::app::{App, Appearance, Message};
use crate::conversation::keys::{RowId, RowKey};
use crate::demo::plan::{PLAN, Stage, plan_id, planned, usage};
use crate::live::prepare::Preparer;
use crate::theme::Pal;

use super::harness::{Harness, Measure, software_renderer, write_png};

const WIDE: (u16, u16) = (1100, 900);
const NARROW: (u16, u16) = (360, 640);

/// The connected sample app with `view` as its open session.
pub(in crate::tests) fn showing(view: SessionView) -> App {
    let (mut app, _) = crate::tests::live::connected();
    show(&mut app, view);
    app
}

pub(in crate::tests) fn show(app: &mut App, view: SessionView) {
    let mut model = (*app.model).clone();
    let session = view.session;
    model.transcripts.insert(session, Arc::new(view));
    model.prepared = Preparer::default().prepare(&model);
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

pub(in crate::tests) fn at(stage: Stage) -> App {
    long(stage, PLAN)
}

pub(super) fn long(stage: Stage, body: &str) -> App {
    let session = crate::demo::model().unwrap().newest().unwrap();
    showing(
        planned(
            session,
            stage,
            Actor::Device(DeviceId::from_bytes([9; 32])),
            body,
        )
        .unwrap(),
    )
}

fn with_usage(change: impl FnOnce(&mut ContextUsage)) -> App {
    let session = crate::demo::model().unwrap().newest().unwrap();
    let mut view = planned(session, Stage::Waiting, Actor::Master, PLAN).unwrap();
    change(view.context.as_mut().unwrap());
    showing(view)
}

fn refused(app: &mut App, plan: u8, failure: IntentFailure) {
    let key = (app.active.unwrap(), plan_id(plan));
    let mut model = (*app.model).clone();
    model.test_outcomes.insert(
        crate::plans::target(key),
        ActionOutcome {
            intent: IntentId::new(1),
            kind: MutationKind::RespondPlan,
            result: Err(failure),
        },
    );
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

fn toggle(app: &mut App, row: RowId) {
    let session = app.active.unwrap();
    drop(app.update(Message::ToggleRow(RowKey { session, row })));
}

/// Draws `app` in both themes and sizes and returns the texts of the last one.
pub(in crate::tests) fn texts(app: &mut App, name: &str) -> Vec<String> {
    let mut texts = Vec::new();
    for (size, (width, height)) in [("wide", WIDE), ("narrow", NARROW)] {
        app.viewport = iced::Size::new(f32::from(width), f32::from(height));
        drop(app.update(Message::Noop));
        crate::tests::scratch::lay(app);
        app.sidebar = size == "wide";
        for dark in [false, true] {
            app.appearance = Appearance::new(app.appearance.settings(), dark);
            let mut harness =
                Harness::with_renderer(app.view(), width, height, software_renderer());
            // The first layout measures the turns, the next ones follow the end.
            for _ in 0..3 {
                harness.send(
                    &[iced::Event::Window(iced::window::Event::RedrawRequested(
                        std::time::Instant::now(),
                    ))],
                    iced::mouse::Cursor::Unavailable,
                );
                harness = harness.rebuild(app.view());
            }
            let probe = harness.measure();
            no_middle_dot(&probe, name);
            texts = probe.text().map(str::to_owned).collect();
            let pixmap = harness.draw(Pal::new(dark), iced::mouse::Cursor::Unavailable);
            if let Some(directory) = std::env::var_os("HN_CODE_RENDER_PNG_DIR") {
                let theme = if dark { "dark" } else { "light" };
                let name = format!("{name}-{size}-{theme}");
                write_png(&pixmap, std::path::Path::new(&directory), &name);
            }
        }
    }
    texts
}

/// Nothing shows a middle dot.
#[track_caller]
fn no_middle_dot(probe: &Measure, name: &str) {
    let everywhere = Rectangle::with_size(iced::Size::new(f32::INFINITY, f32::INFINITY));
    let texts: Vec<_> = probe.text_regions(everywhere, None).collect();
    for (_, text) in &texts {
        assert!(!text.contains('·'), "{name}: {text}");
    }
}

#[track_caller]
pub(in crate::tests) fn expect(texts: &[String], wanted: &[&str]) {
    for wanted in wanted {
        assert!(
            texts.iter().any(|text| text.contains(wanted)),
            "missing {wanted}: {texts:#?}"
        );
    }
}

#[track_caller]
pub(in crate::tests) fn expect_none(texts: &[String], unwanted: &[&str]) {
    for unwanted in unwanted {
        assert!(
            !texts.iter().any(|text| text.contains(unwanted)),
            "found {unwanted}: {texts:#?}"
        );
    }
}

const ANSWERS: [&str; 3] = ["Start here", "Start fresh", "Not this plan"];

#[test]
fn a_waiting_plan_shows_its_text_and_three_answers() {
    let mut app = at(Stage::Waiting);
    assert_eq!(
        crate::conversation::composer_hint(&app),
        "Say what should change in the plan"
    );
    let seen = texts(&mut app, "waiting");
    expect(&seen, &ANSWERS);
    expect(
        &seen,
        &[
            "Plan ready for you",
            "Add retry to the upload client",
            "Add a note (optional)",
            "Start here: keeps this conversation. 41% of the model's space is used.",
            "Start fresh: the model reads only this plan. Your history stays visible.",
            "Not this plan: puts the plan aside.",
            "Both switch to \"Do the work\".",
        ],
    );
}

#[test]
fn a_plan_cannot_be_answered_while_its_turn_runs() {
    let seen = texts(&mut at(Stage::Proposing), "proposing");
    expect(&seen, &["You can answer when this response is done"]);
    expect_none(&seen, &ANSWERS);
}

#[test]
fn a_replaced_plan_is_folded_and_keeps_no_buttons() {
    let mut app = at(Stage::Revised);
    let seen = texts(&mut app, "revised");
    expect(&seen, &["Replaced by version 2", "Plan, version 2"]);
    toggle(&mut app, RowId::Plan(plan_id(1)));
    let seen = texts(&mut app, "revised-open");
    let buttons = seen.iter().filter(|text| *text == "Start here").count();
    assert_eq!(buttons, 1, "only the newest version can be answered");
}

#[test]
fn accepted_work_says_how_it_started_and_on_which_device() {
    let here = Stage::Accepted(PlanStart::Continue, "");
    let seen = texts(&mut at(here), "accepted-here");
    expect(
        &seen,
        &[
            "Plan accepted on another device. Started here.",
            "Started here from the accepted plan",
        ],
    );
    expect_none(&seen, &ANSWERS);

    let mut fresh = at(Stage::Accepted(PlanStart::Fresh, "Keep the public API."));
    let seen = texts(&mut fresh, "accepted-fresh");
    expect(&seen, &["Started fresh from the accepted plan"]);
    let turn = fresh
        .model
        .transcript(fresh.active.unwrap())
        .unwrap()
        .active_leaf;
    toggle(&mut fresh, RowId::Work(turn.unwrap()));
    texts(&mut fresh, "accepted-fresh-open");
}

#[test]
fn a_plan_put_aside_can_still_be_accepted() {
    let mut app = at(Stage::Aside);
    let seen = texts(&mut app, "aside");
    expect(
        &seen,
        &[
            "Plan put aside on another device",
            "You can still accept it.",
        ],
    );
    expect_none(&seen, &ANSWERS);
    toggle(&mut app, RowId::Plan(plan_id(1)));
    let seen = texts(&mut app, "aside-open");
    expect(&seen, &["Start here", "Start fresh"]);
    expect_none(&seen, &["Not this plan"]);
}

#[test]
fn a_sent_answer_replaces_the_buttons() {
    let mut app = at(Stage::Waiting);
    let key = (app.active.unwrap(), plan_id(1));
    Arc::make_mut(&mut app.model).test_pending.insert(
        crate::plans::target(key),
        PendingView {
            intent: IntentId::new(1),
            kind: MutationKind::RespondPlan,
            state: PendingState::InFlight,
        },
    );
    let seen = texts(&mut app, "sending");
    expect(&seen, &["Sending your answer"]);
    expect_none(&seen, &ANSWERS);
}

#[test]
fn a_refused_answer_says_why_and_what_to_do() {
    let mut app = at(Stage::Waiting);
    refused(
        &mut app,
        1,
        IntentFailure::PlanRefused(PlanRefusal::LaneNotEmpty),
    );
    let seen = texts(&mut app, "refused");
    expect(&seen, &["Remove the queued message first. Or let it run"]);
    expect(&seen, &ANSWERS);
    refused(
        &mut app,
        1,
        IntentFailure::PlanRefused(PlanRefusal::TurnRunning),
    );
    let seen = texts(&mut app, "refused-over");
    expect_none(&seen, &["Wait until the current response is done"]);

    // Another device was first: its decision stands and says so.
    let mut app = at(Stage::Accepted(PlanStart::Continue, ""));
    refused(
        &mut app,
        1,
        IntentFailure::PlanRefused(PlanRefusal::Decided {
            outcome: PlanOutcome::Accepted,
            by: Some(Actor::Device(DeviceId::from_bytes([9; 32]))),
        }),
    );
    let seen = texts(&mut app, "refused-late");
    expect(
        &seen,
        &["Already accepted on another device. That answer counts."],
    );
}

#[test]
fn a_long_plan_keeps_its_buttons_in_reach() {
    let step = "- Move one more call over to the new client and run its tests.\n";
    let body = format!("# Steps\n\n{}", step.repeat(24 * 1024 / step.len() - 1));
    let mut app = long(Stage::Waiting, &body);
    texts(&mut app, "long");
    let height = f32::from(NARROW.1);
    let mut harness = Harness::with_renderer(app.view(), NARROW.0, NARROW.1, software_renderer());
    let probe = harness.measure();
    let window = Rectangle::with_size(iced::Size::new(f32::from(NARROW.0), height));
    let shown: Vec<_> = probe.text_regions(window, None).collect();
    assert!(
        shown.iter().any(|(_, text)| *text == "Start here"),
        "the answers are on screen: {shown:#?}"
    );
    drop(harness);
    let folded = texts(&mut app, "long");
    expect(&folded, &["Show all of the plan"]);
    toggle(&mut app, RowId::PlanWhole(plan_id(1)));
    expect(&texts(&mut app, "long-open"), &["Show less"]);
}

#[test]
fn the_space_shows_as_a_number_with_a_mark() {
    let open = |app: &mut App| drop(app.update(Message::ContextDetails(true)));
    let mut plenty = at(Stage::Waiting);
    expect(&texts(&mut plenty, "space-plenty"), &["41%"]);
    open(&mut plenty);
    expect(
        &texts(&mut plenty, "space-details"),
        &["Model's space", "about 53k of 128k tokens (41%)", "Left"],
    );
    for (name, used, level, figure, advice) in [
        ("near", 86_000, UsageLevel::Near, "67% !", "by itself"),
        ("due", 100_000, UsageLevel::Due, "78% !", "older messages"),
        (
            "full",
            112_000,
            UsageLevel::Full,
            "87% x",
            "start a new session",
        ),
    ] {
        let mut app = with_usage(|held| {
            *held = ContextUsage {
                leaf: held.leaf,
                root: held.root,
                ..usage(used, level)
            };
        });
        open(&mut app);
        expect(
            &texts(&mut app, &format!("space-{name}")),
            &[figure, advice],
        );
    }
}

#[test]
fn an_old_or_unknown_size_makes_nothing_up() {
    let mut stale = with_usage(|held| held.leaf = None);
    drop(stale.update(Message::ContextDetails(true)));
    let seen = texts(&mut stale, "space-stale");
    expect(&seen, &["41% used (updating)"]);
    expect(&seen, &["Start here: keeps this conversation."]);
    expect_none(&seen, &["of the model's space is used"]);

    let mut unknown = with_usage(|held| {
        held.window = UsageWindow::Unknown { assumed: 174_762 };
        held.reply_reserve = 0;
    });
    drop(unknown.update(Message::ContextDetails(true)));
    let seen = texts(&mut unknown, "space-unknown");
    expect(&seen, &["About 53k tokens used, window size unknown"]);
    expect_none(&seen, &["%"]);
}
