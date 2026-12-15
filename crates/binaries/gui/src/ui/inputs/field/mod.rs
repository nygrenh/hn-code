//! A labeled text or credential field with inline feedback.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::advanced::widget::Id;
use iced::widget::{column, text_input};
use iced::{Element, Length};

use crate::app::Message;
use crate::theme::{Radius, Type};

use super::super::{Ctx, Spacing, para};

pub(crate) enum FieldState<'a> {
    Editable(Box<dyn Fn(String) -> Message + 'a>),
    Disabled(Wording),
}

pub(crate) struct Field<'a> {
    ctx: Ctx,
    label: String,
    placeholder: String,
    value: String,
    state: FieldState<'a>,
    id: Option<Id>,
    hint: Option<String>,
    error: Option<String>,
    secure: bool,
    on_submit: Option<Message>,
    quiet: bool,
}

impl<'a> Field<'a> {
    pub(crate) fn new(
        ctx: Ctx,
        label: impl Into<String>,
        placeholder: impl Into<String>,
        value: impl Into<String>,
        state: FieldState<'a>,
    ) -> Self {
        Self {
            ctx,
            label: label.into(),
            placeholder: placeholder.into(),
            value: value.into(),
            state,
            id: None,
            hint: None,
            error: None,
            secure: false,
            on_submit: None,
            quiet: false,
        }
    }

    pub(crate) fn id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub(crate) fn error(mut self, error: impl Into<String>) -> Self {
        self.error = Some(error.into());
        self
    }

    pub(crate) const fn secure(mut self, secure: bool) -> Self {
        self.secure = secure;
        self
    }

    pub(crate) fn on_submit(mut self, message: Message) -> Self {
        self.on_submit = Some(message);
        self
    }

    pub(crate) const fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }
}

impl<'a> From<Field<'a>> for Element<'a, Message> {
    #[expect(clippy::disallowed_methods, reason = "implements the labeled field")]
    fn from(field: Field<'a>) -> Self {
        let ctx = field.ctx;
        let pal = ctx.pal;
        let mut input = text_input(&field.placeholder, &field.value)
            .size(ctx.text_size(Type::Body))
            .padding([ctx.space(Spacing::Sm), ctx.space(Spacing::Md)])
            .width(Length::Fill)
            .secure(field.secure)
            .style(crate::theme::field(pal, ctx.radius(Radius::Md)));
        if let Some(id) = field.id {
            input = input.id(id);
        }
        let mut detail = None;
        match field.state {
            FieldState::Editable(callback) => {
                input = input.on_input(callback).on_submit_maybe(field.on_submit);
            }
            FieldState::Disabled(reason) => detail = Some(reason.headline.into_owned()),
        }
        let mut elements = column![]
            .spacing(ctx.space(Spacing::Xxs))
            .width(Length::Fill);
        if !field.quiet {
            elements = elements.push(para(ctx, field.label, Type::Small, pal.text));
        }
        elements = elements.push(input);
        if let Some(error) = field.error {
            elements = elements.push(para(ctx, error, Type::Small, pal.text));
        }
        if let Some(detail) = detail.or(field.hint) {
            elements = elements.push(para(ctx, detail, Type::Caption, pal.muted));
        }
        elements.into()
    }
}
