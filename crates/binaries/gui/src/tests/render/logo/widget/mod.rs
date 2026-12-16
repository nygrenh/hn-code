//! The drawn logo fills one line and tells the host how many cells it has.
use crate::prelude::*;

use client_logo::Cells;
use iced::{Event, mouse, window};

use crate::app::Message;
use crate::logo::LogoMsg;

use super::super::harness::{Harness, context};
use super::demo;

fn measures(app: &crate::app::App) -> Vec<Cells> {
    let ctx = app.view_ctx();
    let mut harness = Harness::new(crate::sidebar::view(app, ctx), 300, 200);
    let redraw = Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()));
    harness
        .send(&[redraw], mouse::Cursor::Unavailable)
        .into_iter()
        .filter_map(|message| {
            if let Message::Logo(LogoMsg::Measured(cells)) = message {
                Some(cells)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_new_width_is_published_once() {
    let mut app = demo();
    let cells = measures(&app);
    let [first] = cells.as_slice() else {
        panic!("one measure, got {cells:?}");
    };
    assert!(
        (Cells::new(10)..=Cells::SIDEBAR).contains(first),
        "{first:?}"
    );
    drop(app.update(Message::Logo(LogoMsg::Measured(*first))));
    assert_eq!(measures(&app), []);
}

/// Guards against the renderer breaking a span into one glyph per line, which
/// text probes and paragraph measurement both miss.
#[test]
fn the_name_is_drawn_along_the_line() {
    let app = demo();
    let ctx = context(iced::Size::new(200.0, 40.0), true, 1.0);
    let show = app.logo.director().show();
    let logo = crate::ui::Logo::new(ctx, show, std::time::Instant::now()).cells(Cells::SIDEBAR);
    let mut harness = Harness::new(logo, 200, 40);
    let pixmap = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
    let background = pixmap.pixel(199, 39).expect("corner");
    // Where the middle letters of the name sit at the default size.
    for x in [34..42, 42..50, 50..58] {
        let inked = x
            .clone()
            .any(|x| (0..40).any(|y| pixmap.pixel(x, y).is_some_and(|p| p != background)));
        assert!(inked, "nothing drawn at {x:?}");
    }
}

#[test]
fn the_top_bar_logo_measures_as_collapsed() {
    let app = demo();
    let ctx = app.view_ctx();
    let logo = app.logo_view(ctx, Some(Cells::COLLAPSED));
    let mut harness = Harness::new(logo, 200, 40);
    let redraw = Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()));
    let sent = harness.send(&[redraw], mouse::Cursor::Unavailable);
    assert!(
        sent.iter()
            .any(|message| matches!(message, Message::Logo(LogoMsg::Measured(Cells::COLLAPSED)))),
        "{sent:?}"
    );
}
