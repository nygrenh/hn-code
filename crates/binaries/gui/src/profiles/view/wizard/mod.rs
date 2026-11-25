//! Provider, model and review stages of profile creation.
use crate::prelude::*;

use iced::widget::{Space, button, checkbox, column, row, text_input};
use iced::{Element, Fill};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::profiles::{ProfileForm, ProfilesMsg, SetupStep, kind};
use crate::theme;
use crate::ui::Look;

use super::{form as fields, msg};

pub(super) fn form<'a>(app: &'a App, l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(10);
    match form.step {
        Some(SetupStep::Provider) => {
            col = col
                .push(fields::caption(l, "1 OF 3 · PROVIDER AND CREDENTIALS"))
                .push(fields::master_pick(app, l, form))
                .push(fields::kind_pick(app, l, form))
                .push(
                    text_input("API key (blank stores none)", form.secret.expose())
                        .secure(true)
                        .on_input(|s| msg(ProfilesMsg::Secret(SecretText::new(s))))
                        .on_submit(msg(ProfilesMsg::Next))
                        .padding([6, 10])
                        .style(theme::field(p)),
                )
                .push(fields::input(
                    l,
                    "Base URL (provider default when empty)",
                    &form.base_url,
                    ProfilesMsg::BaseUrl,
                ));
        }
        Some(SetupStep::Model) => {
            col = col
                .push(fields::caption(l, "2 OF 3 · CHOOSE A MODEL"))
                .push(fields::input(
                    l,
                    "Model id",
                    &form.model,
                    ProfilesMsg::Model,
                ));
            if form.is_openrouter() {
                col = col.push(super::models::list(l, form));
            }
            col = col.push(fields::input(
                l,
                "Profile name (defaults to model id)",
                &form.name,
                ProfilesMsg::Name,
            ));
        }
        Some(SetupStep::Review) => {
            let target = form.target(&app.model);
            let master = target
                .and_then(|id| app.model.masters.iter().find(|master| master.id == id))
                .map_or("Choose a master", |master| master.label.as_str());
            let offers = target.and_then(|id| app.catalog.offers.get(&id));
            let provider = form
                .kind
                .map(|kind| kind::label(offers, kind))
                .unwrap_or_default();
            let base_url = if form.base_url.trim().is_empty() {
                "Provider default"
            } else {
                form.base_url.trim()
            };
            col = col
                .push(fields::caption(l, "3 OF 3 · REVIEW AND CREATE"))
                .push(l.label(format!("{} · {}", form.name, form.model), 14.0, p.text))
                .push(l.label(format!("Master: {master}"), 12.0, p.muted))
                .push(l.label(format!("Provider: {provider}"), 12.0, p.muted))
                .push(l.label(format!("Base URL: {base_url}"), 12.0, p.muted))
                .push(l.label(
                    format!("Reasoning: {}", form.params.reasoning_label()),
                    12.0,
                    p.muted,
                ))
                .push(l.label(
                    if form.secret.is_blank() {
                        "No API key will be stored."
                    } else {
                        "The API key will be stored securely on the master."
                    },
                    12.0,
                    p.muted,
                ))
                .push(
                    checkbox(form.advanced)
                        .label("Advanced settings")
                        .on_toggle(|open| msg(ProfilesMsg::Advanced(open))),
                );
            if form.advanced {
                col = col.push(super::params::section(l, form));
                if form.is_openrouter() {
                    col = col.push(super::routing::section(l, form));
                }
            }
        }
        None => {}
    }
    if form.step == Some(SetupStep::Review) {
        col = col.push(fields::footer(app, l, form));
    } else if let Some(note) = &form.note {
        col = col.push(l.label(note.as_str(), 12.0, p.amber));
    }
    let mut nav = row![].spacing(8);
    if form.step != Some(SetupStep::Provider) {
        nav =
            nav.push(button("Back").on_press_maybe((!form.adding).then(|| msg(ProfilesMsg::Back))));
    }
    nav = nav.push(Space::new().width(Fill));
    if form.step != Some(SetupStep::Review) {
        nav = nav.push(
            button("Continue").on_press_maybe((!form.adding).then(|| msg(ProfilesMsg::Next))),
        );
    }
    col.push(nav).into()
}
