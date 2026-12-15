//! A bounded multiline editor with explicit keyboard submission.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::advanced::widget::Id;
use iced::keyboard::{Key, key::Named};
use iced::widget::{column, text_editor};
use iced::{Element, Length};

use crate::app::{CommandId, Message};
use crate::theme::Type;

use super::super::{Ctx, Spacing, para};

pub(crate) enum EditorState<'a> {
    Editable(Box<dyn Fn(text_editor::Action) -> Message + 'a>),
    Disabled(Wording),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Submit {
    Enter,
    CtrlEnter,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum EditorHeight {
    #[default]
    Composer,
    Panel,
}

impl EditorHeight {
    const fn bounds(self) -> (f32, f32) {
        match self {
            Self::Composer => (48.0, 220.0),
            Self::Panel => (60.0, 240.0),
        }
    }
}

pub(crate) struct Editor<'a> {
    ctx: Ctx,
    content: &'a text_editor::Content,
    state: EditorState<'a>,
    id: Option<Id>,
    placeholder: Option<String>,
    height: EditorHeight,
    submit: Option<(Submit, Message)>,
}

impl<'a> Editor<'a> {
    pub(crate) fn new(ctx: Ctx, content: &'a text_editor::Content, state: EditorState<'a>) -> Self {
        Self {
            ctx,
            content,
            state,
            id: None,
            placeholder: None,
            height: EditorHeight::Composer,
            submit: None,
        }
    }

    pub(crate) fn id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub(crate) fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    pub(crate) const fn height(mut self, height: EditorHeight) -> Self {
        self.height = height;
        self
    }

    pub(crate) fn submit(mut self, submit: Submit, action: Message) -> Self {
        self.submit = Some((submit, action));
        self
    }
}

impl<'a> From<Editor<'a>> for Element<'a, Message> {
    #[expect(
        clippy::disallowed_methods,
        reason = "implements the bounded multiline editor"
    )]
    fn from(editor: Editor<'a>) -> Self {
        let ctx = editor.ctx;
        let (min, height) = editor.height.bounds();
        let max = if ctx.size == super::super::SizeClass::Compact
            && editor.height == EditorHeight::Composer
        {
            160.0
        } else {
            height
        };
        // The resting height grows only when one line no longer fits.
        let line = ctx.text_size(Type::Prose) * Type::Prose.style().line;
        let min = min.max(line + 2.0 * ctx.space(Spacing::Sm));
        let max = ctx.scaled(max).max(min);
        let mut input = text_editor(editor.content)
            .size(ctx.text_size(Type::Prose))
            .line_height(Type::Prose.style().line)
            .padding(ctx.space(Spacing::Sm))
            .min_height(min)
            .max_height(max)
            .style(crate::theme::editor(ctx.pal));
        if let Some(id) = editor.id {
            input = input.id(id);
        }
        if let Some(placeholder) = editor.placeholder {
            input = input.placeholder(placeholder);
        }
        match editor.state {
            EditorState::Editable(edit) => input
                .on_action(edit)
                .key_binding(move |key| {
                    if CommandId::from_key(key.key.as_ref(), key.modifiers).is_some() {
                        return None;
                    }
                    if matches!(key.status, text_editor::Status::Focused { .. })
                        && key.key.as_ref() == Key::Named(Named::Enter)
                        && let Some((submit, message)) = &editor.submit
                        && match submit {
                            Submit::Enter => key.modifiers.is_empty(),
                            Submit::CtrlEnter => key.modifiers.control() && !key.modifiers.shift(),
                        }
                    {
                        return Some(text_editor::Binding::Custom(message.clone()));
                    }
                    text_editor::Binding::from_key_press(key)
                })
                .into(),
            EditorState::Disabled(reason) => column![
                input,
                para(
                    ctx,
                    reason.headline.into_owned(),
                    Type::Caption,
                    ctx.pal.muted
                ),
            ]
            .width(Length::Fill)
            .spacing(ctx.space(Spacing::Xxs))
            .into(),
        }
    }
}
