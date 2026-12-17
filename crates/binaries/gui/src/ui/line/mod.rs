//! Single-line text shaped at grapheme boundaries.
use crate::prelude::*;

use std::borrow::Cow;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget;
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{
    Color, Element, Event, Font, Length, Pixels, Rectangle, Size, Vector, alignment, mouse,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::Message;

use super::Ctx;
use super::action::tip_body;
use super::host::{Custom, Kids, Refs, host};
use crate::theme::Type;
use tip::PassiveTip;

mod tip;

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

pub(crate) struct Line<'a> {
    source: String,
    font: Font,
    pixels: f32,
    line: f32,
    scale: Ctx,
    color: Color,
    width: Length,
    tip: Option<Element<'a, Message>>,
}

#[derive(Default)]
pub(crate) struct State {
    cache: Option<Shaped>,
    hovered: bool,
}

struct Shaped {
    source: String,
    font: Font,
    pixels: f32,
    line: f32,
    width: f32,
    prefix: String,
    paragraph: Paragraph,
    truncated: bool,
}

impl<'a> Line<'a> {
    pub(crate) fn new(ctx: Ctx, source: impl Into<String>) -> Self {
        let source = source.into();
        let tip = (!source.trim().is_empty()).then(|| tip_body(ctx, source.clone()));
        Self {
            source,
            font: Font::DEFAULT,
            pixels: ctx.text_size(Type::Body),
            line: Type::Body.style().line,
            scale: ctx,
            color: ctx.pal.text,
            width: Length::Shrink,
            tip,
        }
    }

    pub(crate) const fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub(crate) fn size(mut self, t: Type) -> Self {
        self.pixels = self.scale.text_size(t);
        self.line = t.style().line;
        if self.font == Font::DEFAULT {
            self.font.weight = t.style().weight;
        }
        self
    }

    pub(crate) const fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub(crate) const fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    pub(super) fn has_text(&self) -> bool {
        !self.source.trim().is_empty()
    }

    fn make_shape(&self, width: f32) -> Shaped {
        crate::perf::count(|c| c.lines_reshaped += 1);
        let text = if !self.has_text() {
            Cow::Borrowed("")
        } else if self.source.contains(['\n', '\r']) {
            Cow::Owned(self.source.replace(['\n', '\r'], " "))
        } else {
            Cow::Borrowed(self.source.as_str())
        };
        let (prefix, paragraph, truncated) = fit(&text, self.font, self.pixels, self.line, width);
        Shaped {
            source: self.source.clone(),
            font: self.font,
            pixels: self.pixels,
            line: self.line,
            width,
            prefix,
            paragraph,
            truncated,
        }
    }
}

fn shape(value: &str, font: Font, pixels: f32, line: f32) -> Paragraph {
    Paragraph::with_text(text::Text {
        content: value,
        bounds: Size::INFINITE,
        font,
        size: Pixels(pixels),
        line_height: text::LineHeight::Relative(line),
        align_x: text::Alignment::Left,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
}

fn fit(value: &str, font: Font, pixels: f32, line: f32, width: f32) -> (String, Paragraph, bool) {
    let full = shape(value, font, pixels, line);
    if value.is_empty() || full.min_width() <= width {
        return (value.to_owned(), full, false);
    }
    let ellipsis = shape("…", font, pixels, line);
    if ellipsis.min_width() > width || width <= 0.0 {
        return (String::new(), shape("", font, pixels, line), true);
    }
    let mut best = ("…".to_owned(), ellipsis, true);
    let ends: Vec<_> = value
        .grapheme_indices(true)
        .skip(1)
        .map(|(index, _)| index)
        .collect();
    let mut low = 0;
    let mut high = ends.len();
    while low < high {
        let middle = low + (high - low) / 2;
        let Some(end) = ends.get(middle).copied() else {
            break;
        };
        let Some(prefix) = value.get(..end) else {
            break;
        };
        let candidate = format!("{prefix}…");
        let paragraph = shape(&candidate, font, pixels, line);
        if paragraph.min_width() <= width {
            best = (candidate, paragraph, true);
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    best
}

impl<'a> From<Line<'a>> for Element<'a, Message> {
    fn from(mut line: Line<'a>) -> Self {
        // The tip is the only child; it shows as an overlay.
        let tip = line.tip.take().into_iter().collect();
        host(line, tip)
    }
}

impl Custom<Message> for Line<'_> {
    type State = State;

    fn state(&self) -> State {
        State::default()
    }

    fn size(&self, _: Refs<'_, '_, Message>) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        state: &mut State,
        _: Kids<'_, '_, Message>,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.width(self.width);
        let width = limits.max().width;
        let cached = state.cache.get_or_insert_with(|| self.make_shape(width));
        if cached.source != self.source
            || cached.font != self.font
            || cached.width.to_bits() != width.to_bits()
            || cached.pixels.to_bits() != self.pixels.to_bits()
            || cached.line.to_bits() != self.line.to_bits()
        {
            *cached = self.make_shape(width);
        }
        let measured = cached.paragraph.min_bounds();
        let size = limits.resolve(
            self.width,
            Length::Shrink,
            Size::new(measured.width.min(width), measured.height.max(self.pixels)),
        );
        layout::Node::new(size)
    }

    fn draw(
        &self,
        state: &State,
        _: Refs<'_, '_, Message>,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some(shaped) = &state.cache
            && let Some(bounds) = layout.bounds().intersection(viewport)
        {
            renderer.fill_paragraph(&shaped.paragraph, layout.position(), self.color, bounds);
        }
    }

    fn operate(
        &mut self,
        state: &mut State,
        _: Kids<'_, '_, Message>,
        layout: Layout<'_>,
        _: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let Some(cached) = &state.cache {
            operation.text(None, layout.bounds(), &cached.prefix);
        }
    }

    fn update(
        &mut self,
        state: &mut State,
        _: Kids<'_, '_, Message>,
        _: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let hovered = state.cache.as_ref().is_some_and(|cached| cached.truncated)
            && cursor.is_over(layout.bounds())
            && cursor.is_over(*viewport);
        if hovered != state.hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _: &State,
        _: Refs<'_, '_, Message>,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
        _: &iced::Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }

    fn overlay<'b>(
        &'b mut self,
        state: &'b mut State,
        children: Kids<'b, '_, Message>,
        layout: Layout<'b>,
        _: &iced::Renderer,
        _: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if !state.hovered || !state.cache.as_ref().is_some_and(|cached| cached.truncated) {
            return None;
        }
        Some(overlay::Element::new(Box::new(PassiveTip {
            content: children.into_iter().next()?,
            anchor: layout.bounds() + translation,
            gap: self.scale.space(super::Spacing::Sm),
        })))
    }
}

#[cfg(test)]
mod tests;
