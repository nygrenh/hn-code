//! Draws one frame: toned cells, the cursor, and the line effects.
use crate::prelude::*;

use client_logo::{CursorShape, Effect, Frame, Tone};
use iced::advanced::Renderer as _;
use iced::advanced::renderer::Quad;
use iced::advanced::text::{self, Renderer as _};
use iced::{Border, Color, Font, Pixels, Point, Rectangle, Size, Vector, alignment, font};

use crate::theme::{HAIRLINE, Pal};

pub(super) type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

/// Cursor height as a share of the text size.
const CURSOR_HEIGHT: f32 = 1.15;
/// Gap before a cursor that covers nothing, as a share of the text size.
pub(super) const CURSOR_GAP: f32 = 0.15;
/// The shell sign's glyph is small in most monospace faces, so it is drawn larger.
const SHELL_SIGN: &str = "›";
const SHELL_SCALE: f32 = 1.45;
/// Half a cell's advance, as a share of the text size.
const CELL_CENTRE: f32 = 0.3;
/// Sideways reach of the degauss wobble.
const WOBBLE: f32 = 5.0;

const FONT: Font = Font {
    weight: font::Weight::Bold,
    ..Font::MONOSPACE
};

/// A single unwrapped line of the logo's face.
pub(super) fn text<Content>(content: Content, size: f32) -> text::Text<Content, Font> {
    text::Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(size),
        line_height: text::LineHeight::Relative(1.0),
        font: FONT,
        align_x: text::Alignment::Left,
        align_y: alignment::Vertical::Center,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    }
}

fn glyph_size(content: &str, text_size: f32) -> f32 {
    if content == SHELL_SIGN {
        text_size * SHELL_SCALE
    } else {
        text_size
    }
}

/// One span as drawn. Unbounded sizes break the line per glyph; a spare cell absorbs rounding.
pub(super) fn line<Content>(
    content: Content,
    at: Size,
    cell: f32,
    size: f32,
) -> text::Text<Content, Font> {
    text::Text {
        bounds: Size::new(at.width + cell * 2.0, at.height.max(size)),
        ..text(content, size)
    }
}

pub(super) struct Painter {
    pub(super) pal: Pal,
    pub(super) bounds: Rectangle,
    pub(super) visible: Rectangle,
    pub(super) cell: f32,
    pub(super) text_size: f32,
}

impl Painter {
    const fn colour(&self, tone: Tone) -> Color {
        match tone {
            Tone::Text => self.pal.text,
            Tone::Accent => self.pal.accent,
            Tone::Root | Tone::Failure => self.pal.red,
            Tone::Caution => self.pal.amber,
            Tone::Dim | Tone::Muted => self.pal.muted,
        }
    }

    /// The window the line shows through, which the CRT effects narrow.
    fn aperture(&self, effect: Option<(Effect, f32)>) -> Rectangle {
        let bounds = self.bounds;
        let band = |width: f32, height: f32| Rectangle {
            x: bounds.center_x() - width / 2.0,
            y: bounds.center_y() - height / 2.0,
            width,
            height,
        };
        let aperture = match effect {
            Some((Effect::PowerOn, t)) => band(bounds.width, (bounds.height * t).max(HAIRLINE)),
            Some((Effect::PowerOff, t)) if t < 0.5 => band(
                bounds.width,
                (bounds.height * (1.0 - 2.0 * t)).max(HAIRLINE),
            ),
            Some((Effect::PowerOff, t)) => {
                band((bounds.width * (2.0 - 2.0 * t)).max(HAIRLINE), HAIRLINE)
            }
            Some((
                Effect::Invert
                | Effect::Stamp
                | Effect::SlideOut
                | Effect::SlideIn
                | Effect::Degauss,
                _,
            ))
            | None => bounds,
        };
        aperture
            .intersection(&self.visible)
            .unwrap_or(Rectangle::new(bounds.position(), Size::ZERO))
    }

    fn offset(&self, effect: Option<(Effect, f32)>) -> Vector {
        match effect {
            Some((Effect::SlideOut, t)) => Vector::new(0.0, -t * self.bounds.height),
            Some((Effect::SlideIn, t)) => Vector::new(0.0, (1.0 - t) * self.bounds.height),
            Some((Effect::Degauss, t)) => Vector::new(
                (t * 3.0 * std::f32::consts::TAU).sin() * (1.0 - t) * WOBBLE,
                0.0,
            ),
            Some((Effect::Invert | Effect::Stamp | Effect::PowerOn | Effect::PowerOff, _))
            | None => Vector::ZERO,
        }
    }

    fn cells(&self, offset: Vector, column: u16, count: u16) -> Rectangle {
        let height = self.text_size * CURSOR_HEIGHT;
        Rectangle {
            x: self.bounds.x + offset.x + f32::from(column) * self.cell,
            y: self.bounds.center_y() + offset.y - height / 2.0,
            width: f32::from(count) * self.cell,
            height,
        }
    }

    fn glyphs(
        &self,
        renderer: &mut iced::Renderer,
        content: &str,
        at: Rectangle,
        colour: Color,
        clip: Rectangle,
    ) {
        let size = glyph_size(content, self.text_size);
        // A larger glyph stays centred on its cell.
        let grown = (size - self.text_size) * CELL_CENTRE;
        renderer.fill_text(
            line(content.to_owned(), at.size(), self.cell, size),
            Point::new(at.x - grown, at.center_y()),
            colour,
            clip,
        );
    }

    pub(super) fn paint(
        &self,
        renderer: &mut iced::Renderer,
        frame: &Frame,
        effect: Option<(Effect, f32)>,
        cursor_shown: bool,
    ) {
        let clip = self.aperture(effect);
        if clip.width <= 0.0 || clip.height <= 0.0 {
            return;
        }
        let offset = self.offset(effect);
        let inverted = matches!(effect, Some((Effect::Invert, _)));
        let stamped = matches!(effect, Some((Effect::Stamp, _)));
        renderer.with_layer(clip, |renderer| {
            if inverted {
                let area = self.cells(offset, 0, frame.width().get());
                fill(renderer, area, self.pal.text);
            }
            let mut column = 0;
            for (index, span) in frame.spans.iter().enumerate() {
                let count = u16::try_from(span.text.chars().count()).unwrap_or(u16::MAX);
                let area = self.cells(offset, column, count);
                let mut colour = self.colour(span.tone);
                if stamped && index == 0 {
                    fill(renderer, area, colour);
                    colour = self.pal.sidebar;
                } else if inverted {
                    colour = self.pal.sidebar;
                }
                self.glyphs(renderer, &span.text, area, colour, clip);
                column = column.saturating_add(count);
            }
            if cursor_shown {
                self.cursor(renderer, frame, offset, clip);
            }
        });
    }

    fn cursor(
        &self,
        renderer: &mut iced::Renderer,
        frame: &Frame,
        offset: Vector,
        clip: Rectangle,
    ) {
        let Some(cursor) = frame.cursor else {
            return;
        };
        let covered = frame
            .spans
            .iter()
            .flat_map(|s| s.text.chars())
            .nth(usize::from(cursor.column));
        let mut area = self.cells(offset, cursor.column, 1);
        if covered.is_none() {
            area.x += self.text_size * CURSOR_GAP;
        }
        match cursor.shape {
            CursorShape::Block | CursorShape::Blinking => {
                fill(renderer, area, self.pal.accent);
                if let Some(covered) = covered {
                    let covered = covered.to_string();
                    renderer.with_layer(clip, |renderer| {
                        self.glyphs(renderer, &covered, area, self.pal.sidebar, clip);
                    });
                }
            }
            CursorShape::Hollow => renderer.fill_quad(
                Quad {
                    bounds: area,
                    border: Border {
                        color: self.pal.muted,
                        width: HAIRLINE,
                        ..Border::default()
                    },
                    ..Quad::default()
                },
                Color::TRANSPARENT,
            ),
            CursorShape::Underline => {
                let height = area.height / 6.0;
                let low = Rectangle {
                    y: area.y + area.height - height,
                    height,
                    ..area
                };
                fill(renderer, low, self.pal.accent);
            }
        }
    }
}

fn fill(renderer: &mut iced::Renderer, bounds: Rectangle, colour: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            ..Quad::default()
        },
        colour,
    );
}
