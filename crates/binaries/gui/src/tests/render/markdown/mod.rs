//! Transcript Markdown laid out and driven with real input.
use crate::prelude::*;

use iced::widget::{Space, column};
use iced::{Element, Event, Point, Size, mouse};

use crate::app::Message;
use crate::theme::Type;
use crate::ui::{Ctx, Scroll, Spacing, markdown};

use super::harness::{Harness, context, within, write_png};

const SOURCE: &str = "# Fixed\n\nThe **discount** in `total()` is *now* a percentage, see \
[the docs](https://docs.python.org/3/).\n\n```python\n# a line that is far wider than the narrow \
column it is shown in, so the box has to scroll sideways instead of wrapping it\n\
def total(prices, discount_percent=0):\n    return sum(prices) * (1 - discount_percent / 100)\n```\n\n\
> Both tests pass.\n> They ran once.\n\n1. Read the test\n2. Fix the code\n   - and check it\n\n\
| Test | Result |\n|---|--:|\n| no discount | ok |\n| percentage | ok |\n\n---\n\nDone.";

fn page<'a>(ctx: Ctx, source: &str) -> Element<'a, Message> {
    Scroll::new(
        ctx,
        column![
            markdown(ctx, source, "test", Type::Prose, ctx.pal.text),
            Space::new().height(2_000)
        ]
        .padding(ctx.space(Spacing::Lg)),
    )
    .on_scroll(|viewport| Message::ChatScrolled(viewport.absolute_offset().y, 0.0))
    .height(iced::Fill)
    .into()
}

fn copy_button(harness: &mut Harness<'_>, width: u16, height: u16) -> Point {
    let view = iced::Rectangle::with_size(Size::new(f32::from(width), f32::from(height)));
    let measure = harness.measure();
    let (bounds, _) = measure
        .text_regions(view, None)
        .find(|(_, text)| *text == "Copy")
        .expect("code block copy action");
    assert!(within(bounds, view));
    bounds.center()
}

#[test]
fn code_is_one_box_with_a_copy_action_for_all_of_it() {
    for (width, dark) in [(360, true), (800, false)] {
        let ctx = context(Size::new(f32::from(width), 800.0), dark, 1.0);
        let mut harness = Harness::new(page(ctx, SOURCE), width, 800);
        if let Some(directory) = std::env::var_os("HN_CODE_RENDER_PNG_DIR") {
            let pixmap = harness.draw(ctx.pal, mouse::Cursor::Unavailable);
            write_png(&pixmap, directory.as_ref(), &format!("markdown-{width}"));
        }
        let copy = copy_button(&mut harness, width, 800);
        assert_eq!(harness.measure().text().filter(|t| *t == "Copy").count(), 1);
        let messages = harness.send(
            &[
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(copy),
        );
        let [Message::CopyText(code)] = messages.as_slice() else {
            panic!("one copy, got {messages:?}")
        };
        assert!(code.starts_with("# a line") && code.ends_with("/ 100)"));
        assert_eq!(code.lines().count(), 3);
    }
}

#[test]
fn a_wide_code_block_does_not_trap_the_transcript_wheel() {
    let ctx = context(Size::new(360.0, 600.0), true, 1.0);
    let source = format!("```\n{}\n```", "wide ".repeat(200));
    let mut harness = Harness::new(page(ctx, &source), 360, 600);
    let copy = copy_button(&mut harness, 360, 600);
    let over_code = mouse::Cursor::Available(Point::new(180.0, copy.y + 30.0));
    let wheel = |x, y| {
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x, y },
        })
    };
    let sideways = harness.send(&[wheel(-40.0, 0.0)], over_code);
    assert!(sideways.is_empty(), "{sideways:?}");
    let down = harness.send(&[wheel(0.0, -40.0)], over_code);
    assert!(
        matches!(down.as_slice(), [Message::ChatScrolled(y, _)] if *y > 0.0),
        "{down:?}"
    );
}

#[test]
fn partial_and_hostile_text_lays_out() {
    let ctx = context(Size::new(360.0, 600.0), true, 1.0);
    for (end, _) in SOURCE.char_indices().step_by(17) {
        let source = SOURCE.get(..end).unwrap_or_default();
        Harness::new(page(ctx, source), 360, 600);
    }
    for source in [">".repeat(2_000), "- ".repeat(2_000), "|a".repeat(200)] {
        Harness::new(page(ctx, &source), 360, 600);
    }
}
