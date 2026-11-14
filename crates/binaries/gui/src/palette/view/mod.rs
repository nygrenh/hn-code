//! The palette overlay and its top-bar hint.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{
    Space, column, container, mouse_area, rich_text, row, scrollable, span, stack, text_input,
};
use iced::{Center, Color, Element, Fill, Font, Length, Padding, mouse};

use crate::anim::standard;
use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::sidebar::status_color;
use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD, pad};

use super::{
    Entry, HEADER_H, Hit, INPUT_ID, LIST_ID, LIST_PAD, Lead, MAX_LIST, PaletteMsg, ROW_H, RowKind,
    rows,
};

const WIDTH: f32 = 620.0;

fn msg(m: PaletteMsg) -> Message {
    Message::Palette(m)
}

fn title_spans<'a>(l: Look, title: &str, indices: &[usize]) -> Element<'a, Message> {
    let p = l.pal;
    let mut spans = vec![];
    let mut run = String::new();
    let mut hot = false;
    let mut flush = |run: &mut String, hot: bool| {
        if !run.is_empty() {
            let s = span::<(), Font>(std::mem::take(run))
                .size(l.ui(13.5))
                .color(if hot { p.accent } else { p.text });
            spans.push(if hot { s.font(MEDIUM) } else { s });
        }
    };
    for (i, c) in title.chars().enumerate() {
        let h = indices.contains(&i);
        if h != hot {
            flush(&mut run, hot);
            hot = h;
        }
        run.push(c);
    }
    flush(&mut run, hot);
    rich_text(spans)
        .wrapping(iced::widget::text::Wrapping::None)
        .into()
}

fn item<'a>(l: Look, e: &Entry, h: &Hit, idx: usize) -> Element<'a, Message> {
    let p = l.pal;
    let lead: Element<'a, Message> = match e.lead {
        Lead::Icon(i) => icon(i, 15.0, p.muted).into(),
        Lead::Dot(s) => container(l.status_dot(status_color(p, s), 6.0, false))
            .width(15)
            .center_x(15)
            .into(),
    };
    let title = container(title_spans(l, &e.title, &h.indices)).clip(true);
    let mut r = row![lead, title].spacing(11).align_y(Center);
    if !e.detail.is_empty() {
        let detail = l
            .label(e.detail.clone(), 12.0, p.faint)
            .wrapping(iced::widget::text::Wrapping::None);
        r = r.push(container(detail).clip(true));
    }
    r = r.push(Space::new().width(Fill));
    if !e.hint.is_empty() {
        r = r.push(l.mono(e.hint, 11.0, p.faint));
    }
    let body = container(r)
        .height(ROW_H)
        .center_y(ROW_H)
        .padding([0, 18])
        .width(Fill);
    mouse_area(body)
        .on_move(move |_| msg(PaletteMsg::Hover(idx)))
        .on_press(msg(PaletteMsg::Run(idx)))
        .interaction(mouse::Interaction::Pointer)
        .into()
}

/// The open palette over a dimmed scrim.
pub(crate) fn view<'a>(app: &'a App, look: Look) -> Element<'a, Message> {
    let Some(st) = app.palette.as_ref() else {
        return Space::new().into();
    };
    let t = st.fade.value(standard);
    let l = look.faded(t);
    let p = l.pal;
    let (entries, hits) = app.palette_hits();
    let (rows, total) = rows(&hits);

    let input = row![
        icon(Icon::Search, 16.0, p.muted),
        text_input("Search sessions and commands…", &st.query)
            .id(INPUT_ID)
            .on_input(|s| msg(PaletteMsg::Query(s)))
            .on_submit(msg(PaletteMsg::Submit))
            .size(l.ui(15.0))
            .padding(0)
            .style(theme::bare_input(p)),
        container(l.mono("esc", 10.5, p.faint))
            .padding([2, 6])
            .style(theme::bordered(p, Color::TRANSPARENT, 5.0)),
    ]
    .spacing(12)
    .align_y(Center);
    let input = container(input).padding([14, 18]);
    let line = || {
        container(Space::new())
            .width(Fill)
            .height(1)
            .style(theme::flat(p.border))
    };

    let list: Element<'a, Message> = if hits.is_empty() {
        let none = l.label(
            format!("No results for “{}”", st.query.trim()),
            13.0,
            p.faint,
        );
        container(none).center(Fill).height(84).width(Fill).into()
    } else {
        let mark = container(Space::new().width(2).height(16))
            .style(theme::pill(p.accent, 1.0))
            .center_y(ROW_H);
        let hl = column![
            Space::new().height(st.hl_y),
            container(mark)
                .padding(Padding {
                    left: 6.0,
                    ..Padding::ZERO
                })
                .width(Fill)
                .height(ROW_H)
                .style(theme::pill(p.active, theme::R_MD)),
        ]
        .padding([0, 6])
        .width(Fill)
        .height(total);
        let items = rows.iter().filter_map(|r| match r.kind {
            RowKind::Header(s) => Some(
                container(l.label(s.name(), 10.5, p.faint).font(SEMIBOLD))
                    .height(HEADER_H)
                    .width(Fill)
                    .align_y(iced::alignment::Vertical::Bottom)
                    .padding(pad(0.0, 18.0, 6.0, 18.0))
                    .into(),
            ),
            RowKind::Item(i) => {
                let h = hits.get(i)?;
                Some(item(l, entries.get(h.entry)?, h, i))
            }
        });
        let rows_col = column![
            Space::new().height(LIST_PAD),
            column(items),
            Space::new().height(LIST_PAD)
        ]
        .width(Fill);
        let bar = scrollable::Scrollbar::new()
            .width(5)
            .scroller_width(5)
            .margin(2);
        scrollable(stack![hl, rows_col])
            .id(LIST_ID)
            .on_scroll(|v| msg(PaletteMsg::Scroll(v.absolute_offset().y)))
            .style(theme::scrollbar(p))
            .direction(scrollable::Direction::Vertical(bar))
            .height(Length::Fixed(total.min(MAX_LIST)))
            .into()
    };

    let foot = row![
        l.mono("↑↓ navigate", 10.5, p.faint),
        l.mono("↵ run", 10.5, p.faint),
        Space::new().width(Fill),
        l.label(format!("{} results", hits.len()), 11.0, p.faint),
    ]
    .spacing(14)
    .align_y(Center);

    let shadow = Color::from_rgba(0.0, 0.0, 0.0, (if p.dark { 0.55 } else { 0.18 }) * t);
    let panel = container(column![
        input,
        line(),
        list,
        line(),
        container(foot).padding([8, 18])
    ])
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
    })
    .clip(true);
    // Presses on the panel keep the input focused instead of closing.
    let panel = mouse_area(panel).on_press(msg(PaletteMsg::Refocus));
    let dim = Color::from_rgba(0.0, 0.0, 0.0, (if p.dark { 0.5 } else { 0.28 }) * t);
    let layer = container(container(panel).max_width(WIDTH).width(Fill))
        .width(Fill)
        .height(Fill)
        .align_x(Center)
        .padding(Padding {
            top: 78.0 + 18.0 * t,
            right: 16.0,
            bottom: 16.0,
            left: 16.0,
        })
        .style(theme::flat(dim));
    mouse_area(layer)
        .on_press(msg(PaletteMsg::Close))
        .interaction(mouse::Interaction::Idle)
        .into()
}

/// Top-bar button that opens the palette.
pub(crate) fn hint<'a>(l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let r = row![
        icon(Icon::Search, 13.0, p.faint),
        l.label("Search or run a command", 12.5, p.muted),
        Space::new().width(Fill),
        l.mono("Ctrl K", 10.5, p.faint)
            .wrapping(iced::widget::text::Wrapping::None),
    ]
    .spacing(8)
    .align_y(Center);
    let btn = iced::widget::button(r)
        .width(Fill)
        .padding([4, 10])
        .style(theme::outline(p))
        .on_press(msg(PaletteMsg::Toggle));
    container(l.fx(btn, Color::TRANSPARENT, p.hover, theme::R_MD))
        .max_width(320)
        .width(Fill)
        .into()
}
