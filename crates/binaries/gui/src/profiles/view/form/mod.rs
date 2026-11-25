//! The add or edit form: master, name, provider, model with its catalogue,
//! base URL, key, then parameters and routing.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, pick_list, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::projects::MasterChoice;
use crate::theme;
use crate::ui::{Look, SEMIBOLD};

use super::super::{ProfileForm, ProfilesMsg, kind};
use super::msg;

/// A form text field; Enter submits.
pub(super) fn input<'a>(
    l: Look,
    hint: &'a str,
    value: &'a str,
    on: impl Fn(String) -> ProfilesMsg + 'a,
) -> Element<'a, Message> {
    text_input(hint, value)
        .on_input(move |s| msg(on(s)))
        .on_submit(msg(ProfilesMsg::Next))
        .size(l.ui(13.0))
        .padding([6, 10])
        .style(theme::field(l.pal))
        .into()
}

/// A small caption over a group of fields.
pub(super) fn caption<'a>(l: Look, text: &'a str) -> Element<'a, Message> {
    l.label(text, 11.0, l.pal.faint).font(SEMIBOLD).into()
}

pub(super) fn master_pick<'a>(
    app: &'a App,
    l: Look,
    form: &'a ProfileForm,
) -> Option<Element<'a, Message>> {
    if app.model.masters.len() < 2 || form.editing.is_some() {
        return None;
    }
    let masters: Vec<MasterChoice> = app
        .model
        .masters
        .iter()
        .map(|m| MasterChoice(m.id, m.label.clone()))
        .collect();
    let selected = form
        .master
        .and_then(|id| masters.iter().find(|m| m.0 == id).cloned());
    Some(
        pick_list(masters, selected, |m| msg(ProfilesMsg::Master(m)))
            .placeholder("Master")
            .text_size(l.ui(13.0))
            .width(Fill)
            .into(),
    )
}

pub(super) fn kind_pick<'a>(app: &'a App, l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let offers = form
        .target(&app.model)
        .and_then(|master| app.catalog.offers.get(&master));
    if form.editing.is_some() {
        let text = form
            .kind
            .map(|k| kind::label(offers, k))
            .unwrap_or_default();
        return l.label(format!("Provider: {text}"), 12.5, p.muted).into();
    }
    let choices = kind::choices(offers);
    if choices.is_empty() {
        return l
            .label(
                "Provider kinds not reported yet; refresh the list",
                12.0,
                p.faint,
            )
            .into();
    }
    let selected = form
        .kind
        .and_then(|k| choices.iter().find(|c| c.0 == k).cloned());
    pick_list(choices, selected, |c| msg(ProfilesMsg::Kind(c)))
        .placeholder("Provider")
        .text_size(l.ui(13.0))
        .width(Fill)
        .into()
}

pub(super) fn footer<'a>(app: &'a App, l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let ready = app.sink.is_some() && !form.adding && form.check(&app.model).is_ok();
    let label = if form.editing.is_some() {
        "Save"
    } else {
        "Create profile"
    };
    let submit = button(l.label(label, 12.5, if ready { p.text } else { p.faint }))
        .padding([5, 12])
        .style(theme::outline(p))
        .on_press_maybe(ready.then(|| msg(ProfilesMsg::Submit)));
    let mut foot = row![].spacing(8).align_y(Center);
    if let Some(note) = &form.note {
        foot = foot.push(l.label(note.as_str(), 12.0, p.muted));
    }
    foot = foot.push(Space::new().width(Fill));
    if form.editing.is_some() {
        foot = foot.push(
            button(l.label("Cancel", 12.5, p.muted))
                .padding([5, 12])
                .style(theme::outline(p))
                .on_press(msg(ProfilesMsg::EditCancel)),
        );
    }
    foot.push(submit).into()
}

pub(super) fn form<'a>(app: &'a App, l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    if form.editing.is_none() && form.step.is_some() {
        return super::wizard::form(app, l, form);
    }
    let title = match &form.editing {
        Some(editing) => format!("EDIT {}", editing.original.name.to_uppercase()),
        None => "ADD A PROFILE".to_owned(),
    };
    let mut col = column![l.label(title, 11.0, l.pal.faint).font(SEMIBOLD)].spacing(8);
    col = col
        .push(master_pick(app, l, form))
        .push(input(l, "Name", &form.name, ProfilesMsg::Name))
        .push(kind_pick(app, l, form))
        .push(input(l, "Model id", &form.model, ProfilesMsg::Model));
    if form.is_openrouter() {
        col = col.push(super::models::list(l, form));
    }
    col = col.push(input(
        l,
        "Base URL (provider default when empty)",
        &form.base_url,
        ProfilesMsg::BaseUrl,
    ));
    if form.editing.is_none() {
        col = col.push(
            text_input("API key (blank stores none)", form.secret.expose())
                .secure(true)
                .on_input(|s| msg(ProfilesMsg::Secret(SecretText::new(s))))
                .on_submit(msg(ProfilesMsg::Next))
                .size(l.ui(13.0))
                .padding([6, 10])
                .style(theme::field(l.pal)),
        );
    }
    col = col.push(super::params::section(l, form));
    if form.is_openrouter() {
        col = col.push(super::routing::section(l, form));
    }
    col.push(footer(app, l, form)).into()
}
