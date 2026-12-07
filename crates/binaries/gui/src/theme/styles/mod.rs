//! Widget styles over the colour tokens.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{button, container, pick_list, scrollable, text_editor, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector, border, overlay::menu};

use super::{Pal, R_MD, R_SM, alpha};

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
        border: rounded(p.border, 1.0, radius),
        ..Default::default()
    }
}

pub(crate) fn bordered(p: Pal, bg: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        border: rounded(p.border, 1.0, radius),
        ..Default::default()
    }
}

pub(crate) fn pill(bg: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        border: border::rounded(radius),
        ..Default::default()
    }
}

pub(crate) fn composer(p: Pal, focused: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.surface.into()),
        border: rounded(if focused { p.border_strong } else { p.border }, 1.0, 16.0),
        ..Default::default()
    }
}

/// Shadow under the composer; drawn by [`crate::ui::shadowed`].
pub(crate) fn composer_shadow(p: Pal) -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.35 } else { 0.07 }),
        offset: Vector::new(0.0, 4.0),
        blur_radius: 18.0,
    }
}

/// Shadow under tooltips; drawn by [`crate::ui::shadowed`].
pub(crate) fn tooltip_shadow() -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.3),
        offset: Vector::new(0.0, 2.0),
        blur_radius: 8.0,
    }
}

pub(crate) fn tooltip(p: Pal) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.raised.into()),
        border: rounded(p.border_strong, 1.0, R_SM),
        text_color: Some(p.text),
        ..Default::default()
    }
}

// ---- buttons ----
//
// Hover and selected backgrounds are drawn by `anim::backdrop` so they can fade;
// these styles only supply text color and the pressed state.

fn base_btn(bg: Option<Color>, fg: Color, r: f32) -> button::Style {
    button::Style {
        background: bg.map(Background::Color),
        text_color: fg,
        border: border::rounded(r),
        shadow: Shadow::default(),
        snap: false,
    }
}

fn pressed(p: Pal, st: button::Status) -> Option<Color> {
    matches!(st, button::Status::Pressed).then_some(p.active)
}

pub(crate) fn ghost(p: Pal, on: bool, r: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, st| base_btn(pressed(p, st), if on { p.text } else { p.muted }, r)
}

pub(crate) fn nav(p: Pal, selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, st| {
        base_btn(
            pressed(p, st),
            if selected { p.text } else { p.muted },
            R_MD,
        )
    }
}

pub(crate) fn outline(p: Pal) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, st| {
        let mut s = base_btn(pressed(p, st), p.muted, R_MD);
        s.border = rounded(
            if matches!(st, button::Status::Hovered) {
                p.border_strong
            } else {
                p.border
            },
            1.0,
            R_MD,
        );
        s
    }
}

// ---- inputs ----

pub(crate) fn field(p: Pal) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, st| text_input::Style {
        background: Background::Color(p.raised),
        border: rounded(
            match st {
                text_input::Status::Focused { .. } => p.border_strong,
                _ => p.border,
            },
            1.0,
            R_MD,
        ),
        icon: p.muted,
        placeholder: p.faint,
        value: p.text,
        selection: alpha(p.accent, 0.3),
    }
}

pub(crate) fn bare_input(p: Pal) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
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
                border: border::rounded(100),
            },
        };
        s.container = container::Style::default();
        s.vertical_rail = rail;
        s.horizontal_rail = rail;
        s.gap = None;
        s
    }
}
