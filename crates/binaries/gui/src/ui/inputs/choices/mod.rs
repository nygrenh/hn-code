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
use super::super::{
    Action, ActionKind, ActionState, Chip, ChoiceRow, Ctx, Mark, Spacing, Spot, para,
};

/// The picked option's label, its index and the list to choose from; no list when empty.
fn picker<T: PartialEq>(
    title: &str,
    options: impl IntoIterator<Item = T>,
    current: Option<&T>,
    label: impl Fn(&T) -> String,
    pick: impl Fn(T) -> Message,
) -> (String, Option<usize>, Option<Choices>) {
    let selected_label = current.map_or_else(|| title.to_owned(), &label);
    let mut selected = None;
    let entries: Vec<_> = options
        .into_iter()
        .enumerate()
        .map(|(index, option)| {
            if current == Some(&option) {
                selected = Some(index);
            }
            ChoiceEntry {
                label: label(&option),
                state: ChoiceState::Enabled(pick(option)),
            }
        })
        .collect();
    let choices =
        (!entries.is_empty()).then(|| Choices::new(title, entries, selected.unwrap_or_default()));
    (selected_label, selected, choices)
}

fn opens(choices: Option<Choices>, empty: Wording) -> ActionState {
    choices.map_or(ActionState::Disabled(empty), |choices| {
        ActionState::Enabled(Message::Choices(ChoiceMsg::Open(Box::new(choices))))
    })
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
    let (shown, _, choices) = picker(title, options, current, label, pick);
    Action::new(
        format!("{shown} ▾"),
        ActionKind::Secondary,
        opens(choices, empty),
    )
    .view(ctx)
}

/// A compact chip that opens the choices as a dropdown above itself; its face is `shown`.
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
    let (_, selected, choices) = picker(title, options, current, label, pick);
    let spot = Spot::default();
    // An index past the end ticks nothing.
    let choices = choices.map(|choices| {
        choices
            .dropdown(selected.unwrap_or(usize::MAX))
            .above(spot.clone())
    });
    Chip::new(face, opens(choices, empty))
        .menu(false)
        .mark(spot)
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
            Element::from(Focus::new(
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

/// One pick from a few short options as a segmented row, or from described options as rows.
pub(crate) fn choice<'a>(
    ctx: Ctx,
    entries: impl IntoIterator<Item = Choice>,
    selected: Option<usize>,
) -> Element<'a, Message> {
    let entries: Vec<_> = entries.into_iter().collect();
    if entries.len() <= 4 && entries.iter().all(|entry| entry.detail.is_none()) {
        return row(entries.into_iter().enumerate().map(|(index, entry)| {
            Action::new(entry.label, ActionKind::Secondary, entry.state)
                .selected(selected == Some(index))
                .checked(selected == Some(index))
                .view(ctx)
        }))
        .spacing(ctx.space(Spacing::Xxs))
        .wrap()
        .into();
    }
    column(entries.into_iter().enumerate().map(|(index, entry)| {
        let mut item = ChoiceRow::new(
            entry.label,
            Mark::Tick(selected == Some(index)),
            entry.state,
        );
        if let Some(detail) = entry.detail {
            item = item.detail(detail);
        }
        item.view(ctx)
    }))
    .spacing(ctx.space(Spacing::Xxs))
    .width(Length::Fill)
    .into()
}
