//! Step 2: the API key and, for compatible servers, the server address.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use client_state::view::ProviderKind;
use iced::widget::row;
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::theme;
use crate::ui::{Ctx, Field as InputField, FieldState};
use crate::wizard::field;

use super::super::super::{Field, ProfileForm, ProfilesMsg, Step};
use super::super::page::shown;
use super::super::{input, msg, small};
use super::{intro, stack, toggle};

const OPENAI_URL: &str = "https://api.openai.com";

/// The masked key field with its Show button.
fn key_input<'a>(
    l: Ctx,
    form: &'a ProfileForm,
    hint: &'a str,
    on: fn(SecretText) -> ProfilesMsg,
) -> Element<'a, Message> {
    let shown = form.show_key;
    let text = InputField::new(
        l,
        "API key",
        hint,
        form.secret.expose(),
        FieldState::Editable(Box::new(move |s| msg(on(SecretText::new(s))))),
    )
    .id("profile-api-key")
    .secure(!shown)
    .quiet();
    let label = if shown { "Hide" } else { "Show" };
    row![text, small(l, label, Some(ProfilesMsg::ShowKey(!shown)))]
        .spacing(Spacing::Sm.pixels())
        .align_y(Center)
        .into()
}

pub(super) fn body<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let openrouter = form.kind == Some(ProviderKind::OpenRouter);
    let mut items = Vec::new();
    if form.editing.is_some() {
        items.push(stored_key(app, l, form));
    } else {
        let (help, hint) = if openrouter {
            (
                "Paste your OpenRouter key. It is stored on the master and never shown again.",
                "sk-or-…",
            )
        } else {
            (
                "Paste the key for this server, or leave it empty if it needs none (a local server, for example).",
                "Leave empty if none is needed",
            )
        };
        let error = shown(app, form, Step::Connection, Field::Key);
        items.push(field(
            l,
            "API key",
            Some(help),
            error,
            key_input(l, form, hint, ProfilesMsg::Secret),
        ));
    }
    if !openrouter || form.editing_form() || !form.base_url.trim().is_empty() {
        let (label, help) = if openrouter {
            (
                "Custom address (optional)",
                "Only change this if you use a proxy in front of OpenRouter.",
            )
        } else {
            (
                "Server address (optional)",
                "Leave empty for OpenAI. For another server enter its address, for example http://localhost:11434/v1.",
            )
        };
        let error = shown(app, form, Step::Connection, Field::BaseUrl);
        items.push(field(
            l,
            label,
            Some(help),
            error,
            input(l, OPENAI_URL, &form.base_url, ProfilesMsg::BaseUrl).id("profile-address"),
        ));
    }
    if !form.editing_form() {
        items.insert(0, intro(l, "How should the master reach the provider?"));
        items.push(
            l.label("Your key stays on the master.", 11.5, p.faint)
                .into(),
        );
    }
    stack(items)
}

/// While editing: the key is stored, and may be replaced.
pub(in crate::profiles::view) fn stored_key<'a>(
    app: &'a App,
    l: Ctx,
    form: &'a ProfileForm,
) -> Element<'a, Message> {
    let p = l.pal;
    let has = form.editing.as_ref().is_some_and(|e| e.original.has_secret);
    let state = if has {
        "An API key is stored on the master."
    } else {
        "No API key is stored."
    };
    let mut col = iced::widget::column![
        l.label("API key", 12.5, p.text).font(crate::ui::MEDIUM),
        l.label(state, 12.0, p.muted),
    ]
    .spacing(Spacing::Sm.pixels());
    if !form.key_only {
        col = col.push(toggle(
            l,
            "Replace the key",
            form.replace_key,
            ProfilesMsg::ReplaceKey,
        ));
    }
    if form.replace_key {
        let error = shown(app, form, Step::Connection, Field::Key);
        col = col.push(field(
            l,
            "New API key",
            None::<&str>,
            error,
            key_input(l, form, "Paste the new key", ProfilesMsg::Secret),
        ));
    }
    col.into()
}
