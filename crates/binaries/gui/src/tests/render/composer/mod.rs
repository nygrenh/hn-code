//! The composer keeps one row at any width, and the transcript's icons wait for hover or focus.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{Mode, ProfileParams, ProfileView, ProviderView, Q};
use iced::advanced::widget::operation::{Focusable, focusable};
use iced::advanced::widget::{Id, Operation};
use iced::widget::text_editor::{Action as Edit, Edit as Change};
use iced::{Event, Point, Rectangle, Size, mouse, window};

use crate::app::{App, Message};
use crate::conversation::INPUT_ID;
use crate::dock::Pane;
use crate::settings::ThemeMode;
use crate::theme::Pal;

use super::harness::{Harness, overlaps, software_renderer, within, write_png};

#[derive(Default)]
struct Controls(Vec<(Option<Id>, Rectangle)>);

impl Operation for Controls {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
        self.0.push((id.cloned(), bounds));
    }

    fn text_input(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: &mut dyn iced::advanced::widget::operation::TextInput,
    ) {
        self.0.push((id.cloned(), bounds));
    }
}

fn controls(harness: &mut Harness<'_>) -> Vec<(Option<Id>, Rectangle)> {
    let mut seen = Controls::default();
    harness.ui.operate(&harness.renderer, &mut seen);
    seen.0
}

fn app(dark: bool) -> App {
    let (mut app, _recorder) = crate::tests::live::connected();
    let theme = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    let settings = crate::settings::Settings {
        theme,
        ..app.appearance.settings()
    };
    app.appearance = crate::app::Appearance::new(settings, true);
    let master = app.active.unwrap().master();
    let offers = app.catalog.offers.entry(master).or_default();
    offers.modes = vec![Mode::Agent, Mode::Plan];
    offers.profiles = vec![ProfileView {
        id: Q::new(
            master,
            client_state::re_exports::ProfileId::from_bytes([9; 16]),
        ),
        name: "qwen4-35b-a3b".into(),
        model: "qwen4-35b-a3b".into(),
        provider: ProviderView::OpenAi,
        base_url: None,
        server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParams::default(),
        has_secret: true,
        revision: 1,
    }];
    for c in "hi".chars() {
        drop(app.update(Message::Edit(Edit::Edit(Change::Insert(c)))));
    }
    app
}

fn png(harness: &mut Harness<'_>, dark: bool, name: &str) {
    let pixmap = harness.draw(Pal::new(dark), mouse::Cursor::Unavailable);
    if let Some(directory) = std::env::var_os("HN_CODE_RENDER_PNG_DIR") {
        write_png(&pixmap, std::path::Path::new(&directory), name);
    }
}

/// The toolbar's controls: everything focusable below the editor.
fn toolbar(harness: &mut Harness<'_>) -> Vec<Rectangle> {
    let all = controls(harness);
    let input = all
        .iter()
        .find_map(|(id, bounds)| (id == &Some(Id::new(INPUT_ID))).then_some(*bounds))
        .expect("composer editor");
    all.iter()
        .filter(|(_, b)| b.y >= input.y + input.height - 1.0 && b.x >= input.x - 40.0)
        .filter(|(_, b)| b.y <= input.y + input.height + 40.0)
        .filter(|(_, b)| b.x + b.width <= input.x + input.width + 40.0)
        .map(|(_, b)| *b)
        .collect()
}

#[test]
fn send_stays_pinned_and_the_row_does_not_overflow() {
    for (width, height, queue) in [(360, 700, false), (900, 700, false), (900, 700, true)] {
        for dark in [false, true] {
            let mut app = app(dark);
            app.viewport = Size::new(f32::from(width), f32::from(height));
            if queue {
                drop(app.update(Message::TogglePane(Pane::Queue)));
            }
            let case = format!("composer-{width}-queue{queue}-dark{dark}");
            let mut harness =
                Harness::with_renderer(app.view(), width, height, software_renderer());
            png(&mut harness, dark, &case);
            let row = toolbar(&mut harness);
            // Model, mode and Send at least.
            assert!(row.len() >= 3, "{case}: {row:?}");
            let window = Rectangle::with_size(Size::new(f32::from(width), f32::from(height)));
            for (index, a) in row.iter().enumerate() {
                assert!(within(*a, window), "{case}: {a:?} leaves the window");
                assert!(a.width >= 20.0, "{case}: {a:?} is crushed");
                for b in row.iter().skip(index + 1) {
                    assert!(!overlaps(*a, *b), "{case}: {a:?} covers {b:?}");
                }
            }
            let labelled = harness.measure().text().any(|text| text == "Session model");
            assert_eq!(labelled, width == 900 && !queue, "{case}");
            let said = harness
                .measure()
                .text()
                .any(|text| text.contains(": connected"));
            assert!(!said || width == 900 && !queue, "{case}");
        }
    }
}

#[test]
fn a_chip_opens_its_choices_just_above_itself() {
    let mut app = app(true);
    app.viewport = Size::new(900.0, 700.0);
    let mut harness = Harness::with_renderer(app.view(), 900, 700, software_renderer());
    png(&mut harness, true, "composer-chips");
    let chip = *toolbar(&mut harness).first().expect("model chip");
    let messages = harness.send(
        &[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        mouse::Cursor::Available(chip.center()),
    );
    drop(harness);
    assert!(!messages.is_empty(), "the chip was not pressed at {chip:?}");
    for message in messages {
        drop(app.update(message));
    }
    let mut harness = Harness::with_renderer(app.view(), 900, 700, software_renderer());
    png(&mut harness, true, "composer-dropdown");
    let row = harness
        .measure()
        .text_regions(Rectangle::with_size(Size::new(900.0, 700.0)), None)
        .filter(|(_, text)| *text == "qwen4-35b-a3b")
        .map(|(bounds, _)| bounds)
        .find(|bounds| bounds.y + bounds.height <= chip.y)
        .expect("choice above the chip");
    assert!((row.x - chip.x).abs() < 60.0, "{row:?} vs {chip:?}");
}

/// Whether anything but the background is drawn inside `area`.
fn painted(pixmap: &tiny_skia::Pixmap, area: Rectangle) -> bool {
    let inner = area.shrink(4.0);
    let mut colors = std::collections::HashSet::new();
    let width = u16::try_from(pixmap.width()).unwrap();
    let height = u16::try_from(pixmap.height()).unwrap();
    for y in (0..height).filter(|y| (inner.y..inner.y + inner.height).contains(&f32::from(*y))) {
        for x in (0..width).filter(|x| (inner.x..inner.x + inner.width).contains(&f32::from(*x))) {
            let pixel = pixmap.pixel(u32::from(x), u32::from(y));
            colors.extend(pixel.map(|p| (p.red(), p.green(), p.blue())));
        }
    }
    colors.len() > 1
}

#[test]
fn message_icons_show_on_hover_and_on_keyboard_focus_only() {
    for (width, dark) in [(360, false), (360, true), (900, false), (900, true)] {
        let mut app = app(dark);
        app.viewport = Size::new(f32::from(width), 2400.0);
        let session = app.active.unwrap();
        let prefix = format!("copy-reply:{}:{}:", session.master(), session.id());
        let turn = app.model.transcript(session).unwrap().turns[0].id;
        let id = Id::from(format!("{prefix}{turn}"));
        let mut harness = Harness::with_renderer(app.view(), width, 2400, software_renderer());
        let pal = Pal::new(dark);
        let icon = controls(&mut harness)
            .into_iter()
            .find_map(|(found, bounds)| (found == Some(id.clone())).then_some(bounds))
            .expect("copy response control");
        let rest = harness.draw(pal, mouse::Cursor::Unavailable);
        assert!(!painted(&rest, icon), "{width} {dark}: shown at rest");
        let over = mouse::Cursor::Available(Point::new(icon.center_x(), icon.center_y()));
        let hovered = harness.draw(pal, over);
        assert!(painted(&hovered, icon), "{width} {dark}: hidden on hover");
        let mut focus = focusable::focus::<()>(id);
        harness.ui.operate(
            &harness.renderer,
            &mut iced::advanced::widget::operation::black_box(&mut focus),
        );
        let redraw = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        drop(harness.send(&[redraw], mouse::Cursor::Unavailable));
        let focused = harness.draw(pal, mouse::Cursor::Unavailable);
        assert!(painted(&focused, icon), "{width} {dark}: hidden with focus");
    }
}
