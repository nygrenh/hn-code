//! Widget styles over the colour tokens.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{container, scrollable, text_editor, text_input};
use iced::{Background, Border, Color, Theme, border};

use super::{HAIRLINE, Pal, Radius, alpha};

fn rounded(c: Color, w: f32, r: f32) -> Border {
    Border {
        color: c,
        width: w,
        radius: r.into(),
    }
}

// ---- containers ----

pub(crate) fn flat(bg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        ..Default::default()
    }
}

pub(crate) fn card(p: Pal, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.surface.into()),
        border: rounded(p.border, HAIRLINE, radius),
        ..Default::default()
    }
}

pub(crate) fn bordered(p: Pal, bg: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        border: rounded(p.border, HAIRLINE, radius),
        ..Default::default()
    }
}

/// A box whose border says that it waits for an answer.
pub(crate) fn outlined(
    p: Pal,
    bg: Color,
    border: Color,
    radius: f32,
) -> impl Fn(&Theme) -> container::Style {
    move |theme| container::Style {
        border: rounded(border, HAIRLINE, radius),
        ..bordered(p, bg, radius)(theme)
    }
}

pub(crate) fn pill(bg: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        border: border::rounded(radius),
        ..Default::default()
    }
}

pub(crate) fn composer(p: Pal, focused: bool, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.surface.into()),
        border: rounded(
            if focused { p.border_strong } else { p.border },
            HAIRLINE,
            radius,
        ),
        ..Default::default()
    }
}

pub(crate) fn tooltip(p: Pal, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.raised.into()),
        border: rounded(p.border_strong, HAIRLINE, radius),
        text_color: Some(p.text),
        ..Default::default()
    }
}

// ---- inputs ----

pub(crate) fn field(
    p: Pal,
    radius: f32,
) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, st| text_input::Style {
        background: Background::Color(p.raised),
        border: rounded(
            match st {
                text_input::Status::Focused { .. } => p.border_strong,
                _ => p.border,
            },
            HAIRLINE,
            radius,
        ),
        icon: p.muted,
        placeholder: p.faint,
        value: p.text,
        selection: alpha(p.accent, 0.3),
    }
}

pub(crate) fn editor(p: Pal) -> impl Fn(&Theme, text_editor::Status) -> text_editor::Style {
    move |_, _| text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        placeholder: p.faint,
        value: p.text,
        selection: alpha(p.accent, 0.3),
    }
}

// ---- scrollbars, panes ----

pub(crate) fn scrollbar(p: Pal) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |theme, st| {
        let mut s = scrollable::default(theme, st);
        let (hot, drag) = match st {
            scrollable::Status::Hovered {
                is_vertical_scrollbar_hovered,
                ..
            } => (is_vertical_scrollbar_hovered, false),
            scrollable::Status::Dragged { .. } => (true, true),
            _ => (false, false),
        };
        let c = if drag {
            p.faint
        } else if hot {
            p.muted
        } else {
            alpha(p.faint, 0.45)
        };
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: c.into(),
                border: border::rounded(Radius::Full.base()),
            },
        };
        s.container = container::Style::default();
        s.vertical_rail = rail;
        s.horizontal_rail = rail;
        s.gap = None;
        s
    }
}
