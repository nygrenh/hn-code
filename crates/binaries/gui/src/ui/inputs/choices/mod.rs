//! Coordinated selection and Boolean controls.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::{column, row, toggler};
use iced::{Element, Length};

use crate::app::Message;
use crate::app::layers::{ChoiceEntry, ChoiceMsg, ChoiceState, Choices};

use super::super::action::{Focus, focus_color};
use super::super::{Action, ActionKind, ActionState, Ctx, Spacing, para};

pub(crate) fn select<'a, T: PartialEq>(
    ctx: Ctx,
    title: &str,
    options: impl IntoIterator<Item = T>,
    current: Option<&T>,
    label: impl Fn(&T) -> String,
    pick: impl Fn(T) -> Message,
    empty: Wording,
) -> Element<'a, Message> {
    let selected_label = current.map_or_else(|| title.to_owned(), &label);
    let mut selected = 0;
    let entries: Vec<_> = options
        .into_iter()
        .enumerate()
        .map(|(index, option)| {
            if current == Some(&option) {
                selected = index;
            }
            ChoiceEntry {
                label: label(&option),
                state: ChoiceState::Enabled(pick(option)),
            }
        })
        .collect();
    let state = if entries.is_empty() {
        ActionState::Disabled(empty)
    } else {
        ActionState::Enabled(Message::Choices(ChoiceMsg::Open(Box::new(Choices::new(
            title, entries, selected,
        )))))
    };
    Action::new(format!("{selected_label} ▾"), ActionKind::Secondary, state).view(ctx)
}

pub(crate) enum SwitchState<'a> {
    Enabled(Box<dyn Fn(bool) -> Message + 'a>),
    Disabled(Wording),
}

#[expect(clippy::disallowed_methods, reason = "implements the labeled switch")]
pub(crate) fn switch<'a>(
    ctx: Ctx,
    label: impl Into<String>,
    value: bool,
    state: SwitchState<'a>,
) -> Element<'a, Message> {
    let label = label.into();
    let control = toggler(value)
        .label(label.clone())
        .text_size(ctx.ui(13.0))
        .size(18)
        .spacing(Spacing::Sm.pixels());
    match state {
        SwitchState::Enabled(toggle) => {
            let press = toggle(!value);
            Element::new(Focus::new(
                control.on_toggle(toggle).into(),
                Some(press),
                focus_color(ctx.pal.surface, ctx.pal.accent),
                None,
                label,
            ))
        }
        SwitchState::Disabled(reason) => column![
            control,
            para(ctx, reason.headline.into_owned(), 11.0, ctx.pal.muted),
        ]
        .spacing(Spacing::Xs.pixels())
        .into(),
    }
}

pub(crate) struct Choice {
    label: String,
    state: ActionState,
    detail: Option<String>,
}

impl Choice {
    pub(crate) fn new(label: impl Into<String>, state: ActionState) -> Self {
        Self {
            label: label.into(),
            state,
            detail: None,
        }
    }

    pub(crate) fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

pub(crate) fn choice<'a>(
    ctx: Ctx,
    entries: impl IntoIterator<Item = Choice>,
    selected: Option<usize>,
) -> Element<'a, Message> {
    let entries: Vec<_> = entries.into_iter().collect();
    if entries.len() <= 4 && entries.iter().all(|entry| entry.detail.is_none()) {
        return row(entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| button(ctx, entry, selected == Some(index), Length::Shrink)))
        .spacing(Spacing::Xs.pixels())
        .wrap()
        .into();
    }
    column(entries.into_iter().enumerate().map(|(index, entry)| {
        let detail = entry.detail.clone();
        let mut item = column![button(ctx, entry, selected == Some(index), Length::Fill)]
            .spacing(Spacing::Xs.pixels())
            .width(Length::Fill);
        if let Some(detail) = detail {
            item = item.push(para(ctx, detail, 11.0, ctx.pal.muted));
        }
        item.into()
    }))
    .spacing(Spacing::Sm.pixels())
    .width(Length::Fill)
    .into()
}

fn button<'a>(ctx: Ctx, entry: Choice, selected: bool, width: Length) -> Element<'a, Message> {
    let title = if selected {
        format!("✓ {}", entry.label)
    } else {
        entry.label
    };
    Action::new(title, ActionKind::Secondary, entry.state)
        .selected(selected)
        .width(width)
        .view(ctx)
}
