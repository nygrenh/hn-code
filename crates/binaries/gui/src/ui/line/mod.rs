//! Single-line text, shaped once and cut at grapheme boundaries.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget;
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Color, Element, Event, Font, Length, Point, Rectangle, Size, Vector, mouse};

use crate::app::Message;
use crate::fonts;

use super::Ctx;
use super::action::tip_body;
use super::host::{Custom, Kids, Refs, host};
use crate::theme::Type;
use shaped::{Shaped, baseline};
use tip::PassiveTip;

mod cut;
mod shaped;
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
        let cached = self.arrange(&mut state.cache, width);
        let measured = cached.full.min_bounds();
        let shown = cached
            .fit
            .cut
            .as_ref()
            .map_or(measured.width, |cut| cut.width);
        let size = limits.resolve(
            self.width,
            Length::Shrink,
            Size::new(shown.min(width), measured.height.max(self.pixels)),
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
        let Some(shaped) = &state.cache else { return };
        let Some(bounds) = layout.bounds().intersection(viewport) else {
            return;
        };
        let origin = layout.position();
        let Some(cut) = &shaped.fit.cut else {
            renderer.fill_paragraph(&shaped.full, origin, self.color, bounds);
            return;
        };
        let mut x = origin.x + cut.start;
        for span in &cut.spans {
            let range = Rectangle {
                x,
                width: span.to - span.from,
                ..bounds
            };
            if let Some(clip) = bounds.intersection(&range) {
                let at = Point::new(x - span.from, origin.y);
                renderer.fill_paragraph(&shaped.full, at, self.color, clip);
            }
            x += range.width;
        }
        if cut.width > 0.0 {
            // Fallback faces can move the line's baseline.
            let drop = baseline(&shaped.full) - baseline(&shaped.ellipsis);
            let at = Point::new(origin.x + cut.ellipsis, origin.y + drop);
            renderer.fill_paragraph(&shaped.ellipsis, at, self.color, bounds);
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
            operation.text(None, layout.bounds(), &cached.fit.visible);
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
        let hovered = state
            .cache
            .as_ref()
            .is_some_and(|cached| cached.fit.cut.is_some())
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
        if !state.hovered
            || !state
                .cache
                .as_ref()
                .is_some_and(|cached| cached.fit.cut.is_some())
        {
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
