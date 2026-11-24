//! The add-profile form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, button, column, pick_list, row, text_input};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::projects::MasterChoice;
use crate::theme;
use crate::ui::{Look, SEMIBOLD};

use super::super::{ProfileForm, ProfilesMsg};
use super::msg;

fn input<'a>(
    l: Look,
    hint: &'a str,
    value: &'a str,
    on: fn(String) -> ProfilesMsg,
) -> Element<'a, Message> {
    text_input(hint, value)
        .on_input(move |s| msg(on(s)))
        .on_submit(msg(ProfilesMsg::Submit))
        .size(l.ui(13.0))
        .padding([6, 10])
        .style(theme::field(l.pal))
        .into()
}

pub(super) fn form<'a>(app: &'a App, l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![l.label("ADD A PROFILE", 11.0, p.faint).font(SEMIBOLD)].spacing(8);
    if app.model.masters.len() > 1 {
        let masters: Vec<MasterChoice> = app
            .model
            .masters
            .iter()
            .map(|m| MasterChoice(m.id, m.label.clone()))
            .collect();
        let selected = form
            .master
            .and_then(|id| masters.iter().find(|m| m.0 == id).cloned());
        col = col.push(
            pick_list(masters, selected, |m| msg(ProfilesMsg::Master(m)))
                .placeholder("Master")
                .text_size(l.ui(13.0))
                .width(Fill),
        );
    }
    let kinds: Vec<&str> = form
        .target(&app.model)
        .and_then(|master| app.catalog.offers.get(&master))
        .map(|o| {
            o.provider_kinds
                .iter()
                .map(|(kind, _)| kind.as_str())
                .collect()
        })
        .unwrap_or_default();
    let provider_hint = if kinds.is_empty() {
        "Provider kind".to_owned()
    } else {
        format!("Provider kind: {}", kinds.join(", "))
    };
    let secret = text_input("API key (blank stores none)", form.secret.expose())
        .secure(true)
        .on_input(|s| msg(ProfilesMsg::Secret(SecretText::new(s))))
        .on_submit(msg(ProfilesMsg::Submit))
        .size(l.ui(13.0))
        .padding([6, 10])
        .style(theme::field(p));
    col = col
        .push(input(l, "Name", &form.name, ProfilesMsg::Name))
        .push(
            text_input(&provider_hint, &form.provider)
                .on_input(|s| msg(ProfilesMsg::Provider(s)))
                .on_submit(msg(ProfilesMsg::Submit))
                .size(l.ui(13.0))
                .padding([6, 10])
                .style(theme::field(p)),
        )
        .push(input(l, "Model", &form.model, ProfilesMsg::Model))
        .push(input(
            l,
            "Base URL (provider default when empty)",
            &form.base_url,
            ProfilesMsg::BaseUrl,
        ))
        .push(secret);
    let ready = app.sink.is_some() && !form.adding && form.check(&app.model).is_ok();
    let add = button(l.label("Add", 12.5, if ready { p.text } else { p.faint }))
        .padding([5, 12])
        .style(theme::outline(p))
        .on_press_maybe(ready.then(|| msg(ProfilesMsg::Submit)));
    let mut foot = row![].spacing(8).align_y(Center);
    if let Some(note) = &form.note {
        foot = foot.push(l.label(note.as_str(), 12.0, p.muted));
    }
    col.push(foot.push(Space::new().width(Fill)).push(add))
        .into()
}
