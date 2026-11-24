//! The settings rows' controls: field rows, segmented picker, stepper, swatch and switch.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, container, row};
use iced::{Center, Color, Element, Fill};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM};

use super::super::{Accent, SettingsMsg, ThemeMode};
use super::msg;

pub(super) fn field<'a>(
    l: Look,
    name: &'a str,
    hint: &'a str,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    let p = l.pal;
    let text = column![l.label(name, 13.0, p.text), l.label(hint, 11.5, p.faint)].spacing(2);
    row![text.width(Fill), control]
        .spacing(12)
        .align_y(Center)
        .into()
}

pub(super) fn segmented<'a>(l: Look, cur: ThemeMode) -> Element<'a, Message> {
    let p = l.pal;
    let btns = ThemeMode::ALL.into_iter().map(|v| {
        let on = v == cur;
        let face = if on { MEDIUM } else { iced::Font::DEFAULT };
        let b = button(
            l.label(v.name(), 12.0, if on { p.text } else { p.muted })
                .font(face),
        )
        .padding([4, 12])
        .style(theme::ghost(p, on, theme::R_SM))
        .on_press(msg(SettingsMsg::Theme(v)));
        l.fx(
            b,
            if on { p.active } else { Color::TRANSPARENT },
            if on { p.active } else { p.hover },
            theme::R_SM,
        )
    });
    container(row(btns).spacing(2))
        .padding(2)
        .style(theme::bordered(p, p.raised, theme::R_MD))
        .into()
}

pub(super) fn stepper<'a>(
    l: Look,
    value: f32,
    step: f32,
    range: (f32, f32),
    to: fn(f32) -> SettingsMsg,
) -> Element<'a, Message> {
    let p = l.pal;
    let btn = |i: Icon, next: f32, enabled: bool| {
        let b =
            button(container(icon(i, 13.0, if enabled { p.muted } else { p.faint })).center(Fill))
                .width(26)
                .height(26)
                .padding(0)
                .style(theme::ghost(p, false, theme::R_SM))
                .on_press_maybe(enabled.then(|| msg(to(next))));
        l.fx(
            b,
            Color::TRANSPARENT,
            if enabled { p.hover } else { Color::TRANSPARENT },
            theme::R_SM,
        )
    };
    let shown = format!("{value:.1}").trim_end_matches(".0").to_owned();
    container(
        row![
            btn(Icon::Minus, value - step, value - step >= range.0 - 0.01),
            container(l.mono(shown, 12.0, p.text))
                .width(34)
                .center_x(34),
            btn(Icon::Plus, value + step, value + step <= range.1 + 0.01),
        ]
        .align_y(Center),
    )
    .padding(2)
    .style(theme::bordered(p, p.raised, theme::R_MD))
    .into()
}

pub(super) fn swatch<'a>(l: Look, a: Accent, on: bool) -> Element<'a, Message> {
    let p = l.pal;
    let (c, _) = a.hex(p.dark);
    let color = theme::hex(c);
    let mark: Element<'a, Message> = if on {
        icon(Icon::Check, 13.0, theme::hex(0x101018)).into()
    } else {
        Space::new().into()
    };
    let dot = container(mark).center(22).style(theme::pill(color, 100.0));
    let ring = if on { color } else { Color::TRANSPARENT };
    let ringed = container(dot).padding(3).style(move |_| container::Style {
        border: iced::Border {
            color: ring,
            width: 1.5,
            radius: 100.0.into(),
        },
        ..Default::default()
    });
    let b = button(ringed)
        .padding(0)
        .style(theme::ghost(p, false, 100.0))
        .on_press(msg(SettingsMsg::Accent(a)));
    l.tip(b, a.name(), None, iced::widget::tooltip::Position::Bottom)
}

pub(super) fn switch<'a>(l: Look, on: bool, to: fn(bool) -> SettingsMsg) -> Element<'a, Message> {
    let p = l.pal;
    let knob = container(Space::new())
        .width(14)
        .height(14)
        .style(theme::pill(if on { p.on_accent } else { p.muted }, 100.0));
    let lead = if on {
        Space::new().width(Fill)
    } else {
        Space::new().width(0)
    };
    let track = container(row![lead, knob])
        .padding(3)
        .width(36)
        .height(20)
        .align_y(Center)
        .style(theme::pill(if on { p.accent } else { p.active }, 100.0));
    button(track)
        .padding(0)
        .style(theme::ghost(p, false, 100.0))
        .on_press(msg(to(!on)))
        .into()
}
