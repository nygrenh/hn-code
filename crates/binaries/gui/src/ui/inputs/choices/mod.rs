//! Coordinated selection and Boolean controls.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::widget::{column, row, toggler};
use iced::{Element, Length};

use crate::app::Message;
use crate::app::layers::{ChoiceEntry, ChoiceMsg, ChoiceState, Choices};
use crate::theme::{IconSize, Radius, Type};

use super::super::action::{Focus, Ring};
use super::super::{Action, ActionKind, ActionState, Chip, Ctx, Spacing, para};

/// The picked option's label and the state that opens the choice list.
fn picker<T: PartialEq>(
    title: &str,
    options: impl IntoIterator<Item = T>,
    current: Option<&T>,
    label: impl Fn(&T) -> String,
    pick: impl Fn(T) -> Message,
    empty: Wording,
) -> (String, ActionState) {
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
    (selected_label, state)
}

pub(crate) fn select<'a, T: PartialEq>(
    ctx: Ctx,
    title: &str,
    options: impl IntoIterator<Item = T>,
    current: Option<&T>,
    label: impl Fn(&T) -> String,
    pick: impl Fn(T) -> Message,
    empty: Wording,
) -> Element<'a, Message> {
    let (shown, state) = picker(title, options, current, label, pick, empty);
    Action::new(format!("{shown} ▾"), ActionKind::Secondary, state).view(ctx)
}

/// A compact chip that opens the same list as [`select`]; its face is `shown`.
pub(crate) fn select_chip<T: PartialEq>(
    title: &str,
    options: impl IntoIterator<Item = T>,
    current: Option<&T>,
    label: impl Fn(&T) -> String,
    shown: impl Fn(&T) -> String,
    pick: impl Fn(T) -> Message,
    empty: Wording,
) -> Chip {
    let face = current.map_or_else(|| title.to_owned(), shown);
    let (_, state) = picker(title, options, current, label, pick, empty);
    Chip::new(face, state).menu(false)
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
        .text_size(ctx.text_size(Type::Body))
        .size(ctx.icon_size(IconSize::Lg))
        .spacing(ctx.space(Spacing::Sm));
    match state {
        SwitchState::Enabled(toggle) => {
            let press = toggle(!value);
            Element::new(Focus::new(
                control.on_toggle(toggle).into(),
                Some(press),
                Ring::on(ctx.pal.surface, ctx.pal.text),
                ctx.radius(Radius::Sm),
                None,
                label,
            ))
        }
        SwitchState::Disabled(reason) => column![
            control,
            para(
                ctx,
                reason.headline.into_owned(),
                Type::Caption,
                ctx.pal.muted
            ),
        ]
        .spacing(ctx.space(Spacing::Xxs))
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
        .spacing(ctx.space(Spacing::Xxs))
        .wrap()
        .into();
    }
    column(entries.into_iter().enumerate().map(|(index, entry)| {
        let detail = entry.detail.clone();
        let mut item = column![button(ctx, entry, selected == Some(index), Length::Fill)]
            .spacing(ctx.space(Spacing::Xxs))
            .width(Length::Fill);
        if let Some(detail) = detail {
            item = item.push(para(ctx, detail, Type::Caption, ctx.pal.muted));
        }
        item.into()
    }))
    .spacing(ctx.space(Spacing::Sm))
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
        .checked(selected)
        .width(width)
        .view(ctx)
}
