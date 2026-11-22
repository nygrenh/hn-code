//! The settings modal view.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, container, mouse_area, row, slider};
use iced::{Center, Color, Element, Fill, Padding, mouse};

use crate::anim::standard;
use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD};

use super::{Accent, CODE_RANGE, Modal, SIDEBAR_RANGE, Settings, SettingsMsg, ThemeMode, UI_RANGE};

const PANEL_W: f32 = 460.0;

fn msg(m: SettingsMsg) -> Message {
    Message::Settings(m)
}

fn field<'a>(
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

fn segmented<'a>(l: Look, cur: ThemeMode) -> Element<'a, Message> {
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

fn stepper<'a>(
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

fn swatch<'a>(l: Look, a: Accent, on: bool) -> Element<'a, Message> {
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

fn switch<'a>(l: Look, on: bool, to: fn(bool) -> SettingsMsg) -> Element<'a, Message> {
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

fn body<'a>(l: Look, s: Settings) -> Element<'a, Message> {
    let p = l.pal;
    let section = |name: &'a str| -> Element<'a, Message> {
        l.label(name, 10.5, p.faint).font(SEMIBOLD).into()
    };
    let line = || {
        container(Space::new())
            .width(Fill)
            .height(1)
            .style(theme::flat(p.border))
    };
    let swatches = row(Accent::ALL.into_iter().map(|a| swatch(l, a, a == s.accent))).spacing(4);
    let width = row![
        slider(SIDEBAR_RANGE.0..=SIDEBAR_RANGE.1, s.sidebar_width, |v| msg(
            SettingsMsg::Sidebar(v.round())
        ))
        .width(120)
        .step(4.0_f32),
        container(l.mono(format!("{:.0}", s.sidebar_width), 12.0, p.muted))
            .width(30)
            .center_x(30),
    ]
    .spacing(8)
    .align_y(Center);
    column![
        section("APPEARANCE"),
        field(
            l,
            "Theme",
            "Follow the desktop or pick one",
            segmented(l, s.theme)
        ),
        field(
            l,
            "Accent colour",
            "Buttons, focus and highlights",
            swatches.into()
        ),
        line(),
        section("TEXT"),
        field(
            l,
            "Interface font size",
            "Transcript, sidebar and menus",
            stepper(l, s.ui_font, 1.0, UI_RANGE, SettingsMsg::UiFont)
        ),
        field(
            l,
            "Code font size",
            "Code, diffs and tool output",
            stepper(l, s.code_font, 0.5, CODE_RANGE, SettingsMsg::CodeFont)
        ),
        line(),
        section("LAYOUT"),
        field(l, "Sidebar width", "Drag to resize", width.into()),
        line(),
        section("MOTION"),
        field(
            l,
            "Reduce motion",
            "Make animations instant",
            switch(l, s.reduce_motion, SettingsMsg::Reduce)
        ),
        line(),
        section("NOTIFICATIONS"),
        field(
            l,
            "Toasts",
            "Approvals, finished and failed turns",
            switch(l, s.toasts, SettingsMsg::Toasts)
        ),
        field(
            l,
            "Desktop notifications",
            "While the window is in the background",
            switch(l, s.desktop_notify, SettingsMsg::DesktopNotify)
        ),
    ]
    .spacing(14)
    .into()
}

/// The modal over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(modal: &Modal, settings: Settings, look: Look) -> Element<'a, Message> {
    let t = modal.fade.value(standard);
    let l = look.faded(t);
    let p = l.pal;
    let header = row![
        l.label("Settings", 15.0, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        l.icon_btn(Icon::X, 14.0, false, msg(SettingsMsg::Close)),
    ]
    .align_y(Center);
    let reset = l.fx(
        button(l.label("Reset to defaults", 12.0, p.muted))
            .padding([5, 10])
            .style(theme::outline(p))
            .on_press(msg(SettingsMsg::Reset)),
        Color::TRANSPARENT,
        p.hover,
        theme::R_MD,
    );
    let content = column![
        header,
        Space::new().height(4),
        body(l, settings),
        Space::new().height(6),
        row![Space::new().width(Fill), reset]
    ]
    .spacing(14);
    let shadow = Color::from_rgba(0.0, 0.0, 0.0, (if p.dark { 0.55 } else { 0.18 }) * t);
    let panel = container(content)
        .padding(20)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(p.surface.into()),
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: 14.0.into(),
            },
            shadow: iced::Shadow {
                color: shadow,
                offset: iced::Vector::new(0.0, 18.0),
                blur_radius: 48.0,
            },
            ..Default::default()
        });
    // Presses on the panel must not reach the scrim.
    let panel = mouse_area(panel).on_press(Message::Noop);
    let dim = Color::from_rgba(0.0, 0.0, 0.0, (if p.dark { 0.5 } else { 0.28 }) * t);
    let layer = container(container(panel).max_width(PANEL_W).width(Fill))
        .width(Fill)
        .height(Fill)
        .align_x(Center)
        .align_y(Center)
        .padding(Padding {
            top: 16.0 + 18.0 * t,
            right: 16.0,
            bottom: 16.0,
            left: 16.0,
        })
        .style(theme::flat(dim));
    mouse_area(layer)
        .on_press(msg(SettingsMsg::Close))
        .interaction(mouse::Interaction::Idle)
        .into()
}
