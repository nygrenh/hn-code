//! The component gallery renders in both themes, and its components react to input.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::PathBuf;

use iced::advanced::widget::{Id, operation::focusable};
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::{Element, Event, Point, Size, mouse};

use crate::app::Message;
use crate::diff::{DiffKind, DiffLine};
use crate::gallery::{FOCUS_ID, Gallery};
use crate::icons::Icon;
use crate::theme::Pal;
use crate::ui::{ActionState, Chip, ChoiceRow, DiffView, Mark, Popover, Side, ToolRow};

use super::harness::{Harness, context, software_renderer, write_png};

/// Tall enough to show the whole page at the default text size.
const PAGE: (u16, u16) = (900, 7000);

fn click(harness: &mut Harness<'_>, point: Point) -> Vec<Message> {
    harness.send(
        &[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        mouse::Cursor::Available(point),
    )
}

fn find(harness: &mut Harness<'_>, width: f32, height: f32, label: &str) -> Point {
    let view = iced::Rectangle::with_size(Size::new(width, height));
    harness
        .measure()
        .text_regions(view, None)
        .find(|(_, text)| *text == label)
        .map_or_else(|| panic!("missing {label}"), |(bounds, _)| bounds.center())
}

#[test]
fn every_component_renders_in_both_themes() {
    let output = std::env::var_os("HN_CODE_RENDER_PNG_DIR").map(PathBuf::from);
    let gallery = Gallery::new();
    let mut renderer = software_renderer();
    for (width, height, scale) in [(360, 12000, 1.5), (PAGE.0, PAGE.1, 1.0)] {
        for dark in [false, true] {
            let size = Size::new(f32::from(width), f32::from(height));
            let ctx = context(size, dark, scale);
            let mut harness = Harness::with_renderer(gallery.view(ctx), width, height, renderer);
            let mut focus = focusable::focus::<()>(Id::new(FOCUS_ID));
            harness.ui.operate(
                &harness.renderer,
                &mut iced::advanced::widget::operation::black_box(&mut focus),
            );
            let probe = harness.measure();
            assert_eq!(probe.focused, [Id::new(FOCUS_ID)]);
            for label in [
                "Type",
                "Keyboard focus",
                "Allow once",
                "Allow for this session",
                "Don't allow",
                "Working…",
                "Waiting for you",
                "Stopping…",
                "Plan first",
                "Searched",
                "Show 2 more lines",
                "Expand",
                "Do the work",
                "Send again",
                "No model server found",
                "Choose another model",
                "Reading folder…",
                "Allowed without asking",
                "Commands are not sandboxed",
                "Start coding",
                "Messages",
                "Prompt logo",
                "Session archived",
                "Parser refactor failed",
                "Approval needed · Parser refactor ×3",
                "+2 more",
            ] {
                assert!(
                    probe.text().any(|text| text == label),
                    "{width} {scale}: missing {label}"
                );
            }
            let pixmap = harness.draw(Pal::new(dark), mouse::Cursor::Unavailable);
            if let Some(directory) = &output {
                let theme = if dark { "dark" } else { "light" };
                write_png(
                    &pixmap,
                    directory,
                    &format!("gallery-{width}-{scale}-{theme}"),
                );
            }
            renderer = harness.into_renderer();
        }
    }
}

#[test]
fn popover_closes_on_escape_and_outside_press() {
    let ctx = context(Size::new(400.0, 400.0), true, 1.0);
    let anchor = Chip::new("Mode", ActionState::Enabled(Message::Noop)).view(ctx);
    let row = ChoiceRow::new(
        "Plan",
        Mark::Tick(true),
        ActionState::Enabled(Message::Noop),
    );
    let popover =
        Popover::new(ctx, anchor, Some(row.view(ctx)), Message::ToggleSidebar).side(Side::Below);
    let mut harness = Harness::new(Element::from(popover), 400, 400);
    let outside = click(&mut harness, Point::new(390.0, 390.0));
    assert!(matches!(outside.as_slice(), [Message::ToggleSidebar]));
    let escape = harness.send(
        &[Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key::Named::Escape),
            modified_key: Key::Named(key::Named::Escape),
            physical_key: key::Physical::Code(key::Code::Escape),
            location: Location::Standard,
            modifiers: Modifiers::default(),
            text: None,
            repeat: false,
        })],
        mouse::Cursor::Unavailable,
    );
    assert!(matches!(escape.as_slice(), [Message::ToggleSidebar]));
}

#[test]
fn chip_choice_and_tool_rows_press_only_when_enabled() {
    let ctx = context(Size::new(400.0, 200.0), false, 1.0);
    let press = || ActionState::Enabled(Message::ToggleSidebar);
    for (element, label) in [
        (Chip::new("Chip", press()).view(ctx), "Chip"),
        (
            ChoiceRow::new("Choice", Mark::Box(false), press()).view(ctx),
            "Choice",
        ),
        (
            ToolRow::new(Icon::File, "Read", "calc.py")
                .disclosure(false, Message::ToggleSidebar)
                .view(ctx),
            "Read",
        ),
    ] {
        let mut harness = Harness::new(element, 400, 200);
        let at = find(&mut harness, 400.0, 200.0, label);
        assert!(
            matches!(click(&mut harness, at).as_slice(), [Message::ToggleSidebar]),
            "{label}"
        );
    }
    for (element, label) in [
        (
            Chip::new(
                "Off",
                ActionState::Disabled(client_present::Wording::label("No")),
            )
            .view(ctx),
            "Off",
        ),
        (
            ChoiceRow::new("Fixed", Mark::Locked, press()).view(ctx),
            "Fixed",
        ),
    ] {
        let mut harness = Harness::new(element, 400, 200);
        let at = find(&mut harness, 400.0, 200.0, label);
        assert!(click(&mut harness, at).is_empty(), "{label}");
    }
}

#[test]
fn long_diffs_offer_the_hidden_rows() {
    let lines: Vec<DiffLine> = (0..10)
        .map(|n| (DiffKind::Add, format!("line {n}")))
        .collect();
    let ctx = context(Size::new(400.0, 400.0), true, 1.0);
    let view = DiffView::new(&lines)
        .limit(4, Message::ToggleSidebar)
        .view(ctx);
    let mut harness = Harness::new(view, 400, 400);
    let at = find(&mut harness, 400.0, 400.0, "Show 6 more lines");
    assert!(matches!(
        click(&mut harness, at).as_slice(),
        [Message::ToggleSidebar]
    ));
}
