//! Every screen diffed over every other on one persistent widget tree, so a
//! widget that trusts state it did not create panics here.
use crate::prelude::*;

use std::collections::HashSet;
use std::sync::Arc;

use client_state::view::{SessionView, TurnState};
use iced::advanced::renderer;
use iced::advanced::widget::operation;
use iced::{Color, Event, Point, Size, keyboard, mouse, window};
use iced_runtime::user_interface::{Cache, UserInterface};

use super::{SURFACES, Surface, fixture, live, settings};
use crate::app::{App, Layer, Message};
use crate::conversation::keys::{RowId, RowKey};
use crate::tests::render::harness::software_renderer;

const SIZE: Size = Size::new(1100.0, 760.0);
const NARROW: Size = Size::new(360.0, 640.0);

/// One exhaustive match: a new layer needs a number here and a screen below.
fn layer_index(layer: &Layer) -> usize {
    match layer {
        Layer::Palette(_) => 0,
        Layer::Settings(_) => 1,
        Layer::Profiles(_) => 2,
        Layer::Projects(_) => 3,
        Layer::Wizard(_) => 4,
        Layer::Device(_) => 5,
        Layer::Masters => 6,
        Layer::FolderPicker(_) => 7,
        Layer::NewSession(_) => 8,
        Layer::Defaults(_) => 9,
        Layer::ConnectForm(_) => 10,
        Layer::DeviceRename(_) => 11,
        Layer::ProjectRename(_) => 12,
        Layer::RevokeDevice(_) => 13,
        Layer::RemoveMaster(_) => 14,
        Layer::Sidebar => 15,
        Layer::SessionMenu(_) => 16,
        Layer::SessionRename(_) => 17,
        Layer::DeleteSession(_) => 18,
        Layer::Resend(_) => 19,
        Layer::ApprovalEditor(_) => 20,
        Layer::QueueEdit(_) => 21,
        Layer::Choices(_) => 22,
        Layer::Confirmation(_) => 23,
        Layer::CloseConsent(_) => 24,
        Layer::Environment(_) => 25,
        Layer::Files(_) => 26,
        Layer::ModelServer(_) => 27,
    }
}

const LAYERS: usize = 28;

fn demo() -> App {
    let mut app = App::new(
        crate::demo::model().expect("demo snapshots"),
        settings(1.0, true),
        true,
        None,
    );
    app.viewport = SIZE;
    app
}

/// The demo with its open transcript changed by `edit`.
fn transcript(edit: impl FnOnce(&mut SessionView)) -> App {
    let mut app = demo();
    let session = app.active.expect("demo session");
    let model = Arc::make_mut(&mut app.model);
    let view = model
        .transcripts
        .get_mut(&session)
        .expect("demo transcript");
    edit(Arc::make_mut(view));
    app
}

fn set_state(view: &mut SessionView, turn: usize, from: usize) {
    let state = view.turns[from].state.clone();
    Arc::make_mut(&mut view.turns[turn]).state = state;
}

/// The same rows and turns in the states a session moves between.
fn turn_states() -> Vec<(&'static str, App)> {
    let running = || {
        demo()
            .model
            .transcript(demo().active.expect("demo session"))
            .expect("demo transcript")
            .turns[1]
            .state
            .clone()
    };
    vec![
        ("turn-finished", transcript(|v| set_state(v, 1, 0))),
        (
            "turn-first-running",
            transcript(|v| {
                set_state(v, 1, 0);
                Arc::make_mut(&mut v.turns[0]).state = running();
            }),
        ),
        ("turn-both-running", transcript(|v| set_state(v, 0, 1))),
        (
            "rows-reversed",
            transcript(|v| {
                for turn in &mut v.turns {
                    Arc::make_mut(turn).entries.reverse();
                }
            }),
        ),
        (
            "rows-thinned",
            transcript(|v| {
                for turn in &mut v.turns {
                    let mut n = 0;
                    Arc::make_mut(turn).entries.retain(|_| {
                        n += 1;
                        n % 2 == 0
                    });
                }
            }),
        ),
        (
            "turns-reversed",
            transcript(|v| {
                v.turns.reverse();
                v.active_path.reverse();
                v.active_leaf = v.active_path.last().copied();
            }),
        ),
        (
            "one-turn",
            transcript(|v| {
                v.turns.remove(0);
                v.active_path.remove(0);
            }),
        ),
        (
            "turn-interrupted",
            transcript(|v| {
                set_state(v, 1, 0);
                if let TurnState::Finished(finish) = &mut Arc::make_mut(&mut v.turns[1]).state {
                    finish.cleanup_incomplete = true;
                }
            }),
        ),
    ]
}

fn other_screens() -> Vec<(&'static str, App)> {
    let mut screens = turn_states();

    let mut gallery = demo();
    gallery.gallery = Some(crate::gallery::Gallery::new());
    screens.push(("gallery", gallery));

    let mut expanded = demo();
    let session = expanded.active.expect("demo session");
    let rows: Vec<_> = expanded
        .model
        .transcript(session)
        .expect("demo transcript")
        .turns
        .iter()
        .flat_map(|turn| &turn.entries)
        .filter_map(crate::conversation::keys::row_id)
        .collect();
    for row in rows {
        if matches!(row, RowId::Tool(_) | RowId::Block(_)) {
            drop(expanded.update(Message::ToggleRow(RowKey { session, row })));
        }
    }
    screens.push(("expanded", expanded));

    let mut activity = demo();
    live::activity(&mut activity);
    screens.push(("activity-live", activity));

    screens.push((
        "empty",
        App::new(
            crate::model::Model::default(),
            settings(1.0, true),
            true,
            None,
        ),
    ));

    let mut unselected = demo();
    unselected.active = None;
    screens.push(("no-session", unselected));

    let mut unloaded = demo();
    Arc::make_mut(&mut unloaded.model).transcripts.clear();
    screens.push(("no-transcript", unloaded));

    let mut moving = demo();
    moving.apply_settings(crate::settings::Settings {
        reduce_motion: false,
        ..moving.appearance.settings()
    });
    screens.push(("animated", moving));

    let mut hidden = demo();
    hidden.sidebar = false;
    hidden.apply_settings(crate::settings::Settings {
        reduce_motion: false,
        ..hidden.appearance.settings()
    });
    screens.push(("sidebar-hidden", hidden));

    screens
}

struct Walker {
    renderer: iced::Renderer,
    cache: Cache,
}

impl Walker {
    /// One window frame: diff, layout, events, operations, overlays and draw.
    fn frame(&mut self, app: &App, size: Size, points: &[Point]) {
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(app.view(), size, cache, &mut self.renderer);
        let mut messages = Vec::new();
        for &at in points {
            let cursor = mouse::Cursor::Available(at);
            // Twice: the overlay a hover opens exists only from the next update.
            for event in [
                Event::Mouse(mouse::Event::CursorMoved { position: at }),
                Event::Window(window::Event::RedrawRequested(std::time::Instant::now())),
            ] {
                let _ = ui.update(
                    &[event],
                    cursor,
                    &mut self.renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut messages,
                );
            }
            ui.draw(
                &mut self.renderer,
                &iced::Theme::Dark,
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                cursor,
            );
        }
        let mut focus = operation::focusable::focus_next::<()>();
        ui.operate(&self.renderer, &mut operation::black_box(&mut focus));
        let _ = ui.update(
            &[
                Event::Keyboard(keyboard::Event::ModifiersChanged(
                    keyboard::Modifiers::SHIFT,
                )),
                Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: -1.0, y: 0.0 },
                }),
            ],
            mouse::Cursor::Available(Point::new(size.width / 2.0, size.height / 2.0)),
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        self.cache = ui.into_cache();
    }
}

/// Points over the whole window, for hovers, tips and hover-only controls.
fn sweep(size: Size) -> Vec<Point> {
    let mut points = Vec::new();
    let mut y = 12.0;
    while y < size.height {
        let mut x = 14.0;
        while x < size.width {
            points.push(Point::new(x, y));
            x += 130.0;
        }
        y += 44.0;
    }
    points
}

#[tokio::test]
async fn every_screen_survives_replacing_every_other() {
    let offline = live::offline().await;
    let offline = (
        offline.model.as_ref(),
        offline.active.expect("offline session"),
    );
    let mut screens = other_screens();
    screens.extend(
        SURFACES
            .iter()
            .map(|&(name, surface)| (name, fixture(surface, SIZE, 1.0, true, offline))),
    );
    screens.push((
        "narrow-sidebar",
        fixture(Surface::Sidebar, NARROW, 1.0, true, offline),
    ));

    let covered: HashSet<_> = screens
        .iter()
        .flat_map(|(_, app)| app.layers.iter().map(layer_index))
        .collect();
    let missing: Vec<_> = (0..LAYERS).filter(|i| !covered.contains(i)).collect();
    assert!(missing.is_empty(), "no screen opens layers {missing:?}");

    let mut walker = Walker {
        renderer: software_renderer(),
        cache: Cache::default(),
    };
    let points = sweep(SIZE);
    let few = [Point::new(560.0, 250.0), Point::new(120.0, 120.0)];
    // Names are printed so a panic says which transition caused it.
    // Each screen over its neighbour, hovered everywhere, then to and from the demo.
    let home = demo();
    for (name, app) in &screens {
        println!("sweep {name}");
        walker.frame(app, SIZE, &points);
        walker.frame(&home, SIZE, &few);
        walker.frame(app, SIZE, &few);
        walker.frame(app, NARROW, &few);
    }
    // Session states share ids, so every order of them is diffed.
    let states = turn_states();
    for (from_name, from) in &states {
        for (to_name, to) in &states {
            println!("{from_name} -> {to_name}");
            walker.frame(from, SIZE, &few);
            walker.frame(to, SIZE, &few);
        }
    }
}
