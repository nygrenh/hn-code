//! The wizard frame: header, body, discard question, phases and footer.
use crate::prelude::*;

use iced::widget::{Space, button, column, container, row, scrollable};
use iced::{Center, Element, Fill};

use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD, pad};

use super::{Flow, Nav, PhaseState, anchored, stepper};

/// Space kept right of the content so the scrollbar never covers it.
const SCROLL_GAP: f32 = 16.0;

/// Everything the frame needs from a wizard.
pub(crate) struct Chrome<'a, M> {
    /// The wizard's name, e.g. "Set up hn-code".
    pub(crate) title: &'a str,
    pub(crate) flow: &'a Flow,
    pub(crate) body: Element<'a, M>,
    /// Label of the primary button on this step.
    pub(crate) primary: &'a str,
    /// Why the primary button is disabled, shown beside it.
    pub(crate) blocked: Option<String>,
    /// Label of the Cancel button; `None` hides it.
    pub(crate) cancel: Option<&'a str>,
    /// Whether a Back button is offered.
    pub(crate) back: bool,
    pub(crate) wrap: fn(Nav) -> M,
}

/// A modal panel over a dimmed scrim; the scrim does nothing when clicked.
pub(crate) fn modal<'a, M: Clone + 'a>(l: Look, body: Element<'a, M>) -> Element<'a, M> {
    let p = l.pal;
    let panel = container(body)
        .padding(24)
        .width(Fill)
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(p.surface.into()),
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: 14.0.into(),
            },
            shadow: iced::Shadow {
                color: iced::Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.55 } else { 0.18 }),
                offset: iced::Vector::new(0.0, 18.0),
                blur_radius: 48.0,
            },
            ..Default::default()
        });
    let dim = iced::Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.5 } else { 0.28 });
    container(container(panel).max_width(640).max_height(600).width(Fill))
        .width(Fill)
        .height(Fill)
        .center(Fill)
        .padding(24)
        .style(theme::flat(dim))
        .into()
}

/// The filled primary button; disabled without `on`.
pub(crate) fn solid<'a, M: Clone + 'a>(l: Look, label: &'a str, on: Option<M>) -> Element<'a, M> {
    let p = l.pal;
    let (bg, fg) = if on.is_some() {
        (p.accent, p.on_accent)
    } else {
        (p.active, p.faint)
    };
    button(l.label(label, 13.0, fg).font(MEDIUM))
        .padding([6, 16])
        .style(move |_, _| button::Style {
            background: Some(bg.into()),
            text_color: fg,
            border: iced::border::rounded(theme::R_MD),
            ..Default::default()
        })
        .on_press_maybe(on)
        .into()
}

/// The outlined secondary button.
pub(crate) fn outline<'a, M: Clone + 'a>(l: Look, label: &'a str, on: M) -> Element<'a, M> {
    let p = l.pal;
    button(l.label(label, 13.0, p.text))
        .padding([6, 14])
        .style(theme::outline(p))
        .on_press(on)
        .into()
}

fn phases<'a, M: 'a>(l: Look, flow: &'a Flow) -> Element<'a, M> {
    let p = l.pal;
    let mut col = column![].spacing(10);
    for phase in flow.submission.phases() {
        let (mark, color, note) = match &phase.state {
            PhaseState::Pending => ("○", p.faint, None),
            PhaseState::Running => ("…", p.amber, Some("working")),
            PhaseState::Done => ("✓", p.green, Some("done")),
            PhaseState::Failed(why) => ("✗", p.red, Some(why.as_str())),
        };
        let mut line = column![
            row![
                l.label(mark, 14.0, color).width(18),
                l.label(phase.label.as_str(), 13.5, p.text),
            ]
            .spacing(6)
        ]
        .spacing(2);
        if let Some(note) = note {
            line = line.push(row![Space::new().width(24), l.label(note, 12.0, color)]);
        }
        col = col.push(line);
    }
    col.into()
}

/// The frame of a wizard step, or of its submission while one runs.
pub(crate) fn frame<'a, M: Clone + 'a>(l: Look, c: Chrome<'a, M>) -> Element<'a, M> {
    let p = l.pal;
    let flow = c.flow;
    let wrap = c.wrap;
    let header = column![
        l.label(c.title, 18.0, p.text).font(SEMIBOLD),
        stepper(l, flow.titles(), flow.current()),
    ]
    .spacing(10);
    let submitting = !flow.submission.phases().is_empty();
    let body = if submitting { phases(l, flow) } else { c.body };
    let failed = flow.submission.failed().is_some();
    let busy = flow.submission.is_busy();
    let primary = if failed {
        solid(l, "Retry", Some(wrap(Nav::Primary)))
    } else if busy {
        solid(l, "Working…", None)
    } else {
        let on = c.blocked.is_none().then(|| wrap(Nav::Primary));
        solid(l, c.primary, on)
    };
    let mut footer = row![].spacing(8).align_y(Center);
    if let Some(label) = c.cancel.filter(|_| !busy) {
        footer = footer.push(outline(l, label, wrap(Nav::Cancel)));
    }
    footer = footer.push(Space::new().width(Fill));
    if let Some(reason) = c.blocked.filter(|_| !submitting) {
        footer = footer.push(l.label(reason, 12.0, p.muted));
    }
    if (c.back && flow.current() > 0 || failed) && !busy {
        footer = footer.push(outline(l, "Back", wrap(Nav::Back)));
    }
    footer = footer.push(primary);
    let mut col = column![
        header,
        anchored(
            scrollable(
                container(body)
                    .padding(pad(2.0, SCROLL_GAP, 2.0, 2.0))
                    .width(Fill)
            )
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(6)
                    .scroller_width(6)
                    .margin(2),
            ))
            .height(Fill)
        ),
    ]
    .spacing(18)
    .height(Fill);
    if flow.confirming() {
        col = col.push(
            container(
                row![
                    l.label("Discard what you entered?", 13.0, p.text),
                    Space::new().width(Fill),
                    outline(l, "Keep editing", wrap(Nav::KeepEditing)),
                    outline(l, "Discard", wrap(Nav::Discard)),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .padding(10)
            .width(Fill)
            .style(theme::bordered(p, theme::alpha(p.amber, 0.14), theme::R_MD)),
        );
    }
    col.push(footer).into()
}

/// The last screen: what happened and the next action.
pub(crate) fn done_screen<'a, M: Clone + 'a>(
    l: Look,
    headline: String,
    detail: String,
    action: &'a str,
    on_action: M,
) -> Element<'a, M> {
    let p = l.pal;
    container(
        column![
            icon(Icon::Check, 30.0, p.green),
            l.label(headline, 20.0, p.text).font(SEMIBOLD),
            l.label(detail, 13.0, p.muted),
            solid(l, action, Some(on_action)),
        ]
        .spacing(12)
        .align_x(Center),
    )
    .center(Fill)
    .into()
}
