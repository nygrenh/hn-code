//! A chunked code block looks like one text and reshapes only what changed.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::RefCell;
use std::time::Instant;

use iced::{Element, Event, Point, mouse, window};

use super::render::harness::{Harness, context};
use crate::app::Message;
use crate::ui::{CodeBlock, Ctx};

const WIDTH: u16 = 420;
/// Tall enough that 400 lines are all laid out, as in the transcript's scroll.
const HEIGHT: u16 = 8000;

fn numbered(lines: usize) -> Vec<String> {
    (0..lines).map(|n| format!("é{n:03}")).collect()
}

/// Lines that stress chunk edges: empty, CR, tabs, wide and plain ASCII runs.
fn awkward() -> String {
    let size = CodeBlock::CHUNK_LINES;
    let mut lines: Vec<String> = (0..size * 3 + 1)
        .map(|n| format!("let x{n} = {n};"))
        .collect();
    lines[2] = "é wide ".repeat(30);
    lines[size - 1] = String::new();
    lines[size] = String::new();
    lines[size + 3] = "\tif a != b && c >= d { -> => }".into();
    lines[size * 2 - 1] = "crlf\r".into();
    lines[size * 2] = "\rprogress".into();
    lines[size * 2 + 1] = "a\rb".into();
    lines[size * 3] = String::new();
    lines.join("\n")
}

fn block(ctx: Ctx, code: &str, whole: bool) -> Element<'static, Message> {
    let block = CodeBlock::new(ctx, code, "chunks").fold(true, Message::CopyText(String::new()));
    if whole { block.unchunked() } else { block }.into()
}

fn frame(harness: &mut Harness<'_>, ctx: Ctx, events: &[Event]) -> Vec<u8> {
    let cursor = mouse::Cursor::Available(Point::new(200.0, 100.0));
    let mut all = events.to_vec();
    all.push(Event::Window(
        window::Event::RedrawRequested(Instant::now()),
    ));
    drop(harness.send(&all, cursor));
    harness.draw(ctx.pal, cursor).data().to_vec()
}

#[test]
fn chunks_paint_the_same_pixels_as_one_text() {
    let size = CodeBlock::CHUNK_LINES;
    let trailing = format!("{}\n", numbered(size).join("\n"));
    let delta = mouse::ScrollDelta::Pixels { x: -90.0, y: 0.0 };
    let sideways = Event::Mouse(mouse::Event::WheelScrolled { delta });
    for scale in [1.0, 1.12, 1.2] {
        let ctx = context(
            iced::Size::new(f32::from(WIDTH), f32::from(HEIGHT)),
            true,
            scale,
        );
        for code in [awkward(), trailing.clone(), numbered(size * 2).join("\n")] {
            let mut chunked = Harness::new(block(ctx, &code, false), WIDTH, HEIGHT);
            let mut whole = Harness::new(block(ctx, &code, true), WIDTH, HEIGHT);
            for events in [&[][..], std::slice::from_ref(&sideways)] {
                let same = frame(&mut chunked, ctx, events) == frame(&mut whole, ctx, events);
                assert!(same, "scale {scale}: {code:?}");
            }
        }
    }
}

thread_local! {
    /// The runs cosmic-text shaped on this thread.
    static SHAPED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Shaping;

impl log::Log for Shaping {
    fn enabled(&self, data: &log::Metadata<'_>) -> bool {
        data.target().starts_with("cosmic_text::shape")
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = record.args().to_string();
        if self.enabled(record.metadata())
            && let Some(run) = line.trim_start().strip_prefix("Run ")
        {
            SHAPED.with_borrow_mut(|runs| runs.push(run.to_owned()));
        }
    }

    fn flush(&self) {}
}

/// Needs a process of its own, as nextest gives it: there is one global logger.
#[test]
fn an_append_reshapes_only_the_last_chunk() {
    log::set_logger(&Shaping).expect("the only logger");
    log::set_max_level(log::LevelFilter::Trace);
    let ctx = context(
        iced::Size::new(f32::from(WIDTH), f32::from(HEIGHT)),
        true,
        1.0,
    );
    let mut lines = numbered(400);
    let last = lines.len() - lines.len() % CodeBlock::CHUNK_LINES;

    let mut harness = Harness::new(block(ctx, &lines.join("\n"), false), WIDTH, HEIGHT);
    let _pixels = frame(&mut harness, ctx, &[]);
    assert!(
        SHAPED.take().iter().any(|run| run.contains("é000")),
        "first frame"
    );

    let kept = harness.suspend();
    lines.push("é400".into());
    let mut harness = Harness::resume(block(ctx, &lines.join("\n"), false), kept, WIDTH, HEIGHT);
    let _pixels = frame(&mut harness, ctx, &[]);
    let shaped = SHAPED.take();
    assert!(shaped.iter().any(|run| run.contains("é400")), "{shaped:#?}");
    for run in &shaped {
        let number = run.split_once("'é").and_then(|(_, rest)| rest.get(..3));
        let number: usize = number.and_then(|n| n.parse().ok()).expect("a code line");
        assert!(number >= last, "{run}");
    }
}
