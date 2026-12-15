//! Step 1: which service provides the model.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::{Fetch, ProviderKind};
use iced::Element;
use iced::widget::{Space, row};

use crate::app::{App, Message};
use crate::projects::MasterChoice;
use crate::ui::Ctx;
use crate::wizard::{choice_card, field};

use super::super::super::{Field, KindChoice, ProfileForm, ProfilesMsg, Step, kind};
use super::super::page::shown;
use super::super::{msg, small};
use super::{intro, stack};

pub(super) fn body<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let p = l.pal;
    let mut items = vec![intro(
        l,
        "Choose the service that runs the model. You can add more profiles later.",
    )];
    if app.model.masters.len() > 1 {
        items.push(masters(app, l, form));
    } else if let Some(master) = app.model.masters.first() {
        let text = format!(
            "The profile will be stored on {}.",
            crate::connection::master_place(&master.label)
        );
        items.push(l.label(text, Type::Small, p.faint).into());
    }
    let master = form.target(&app.model);
    let label = app.profile_master_label(master);
    let status =
        |text: String| -> Element<'a, Message> { l.label(text, Type::Body, p.amber).into() };
    let remote = app.provider_kinds_remote(master);
    match (remote.value, remote.fetch) {
        (Some(_), _) => items.push(cards(app, l, form)),
        (None, Fetch::Idle | Fetch::InFlight) if !app.profile_master_ready(master) => {
            items.push(status(format!("Waiting for {label} to connect…")));
        }
        (None, Fetch::Idle | Fetch::InFlight) => {
            items.push(status(format!("Loading providers from {label}…")))
        }
        (None, Fetch::Failed(_)) => {
            items.push(status(format!(
                "Could not read the providers from {label}."
            )));
            if let Some(master) = master {
                items.push(small(l, "Try again", Some(ProfilesMsg::Refresh(master))));
            }
        }
    }
    if let Some(why) = shown(app, form, Step::Provider, Field::Master) {
        items.push(l.label(why, Type::Small, p.red).into());
    }
    stack(l, items)
}

fn masters<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let chosen = form.target(&app.model);
    let cards = app.model.masters.iter().map(|m| {
        choice_card(
            l,
            m.label.as_str(),
            "Store the model profile and its key here.",
            chosen == Some(m.id),
            msg(ProfilesMsg::Master(MasterChoice(m.id, m.label.clone()))),
        )
    });
    field(
        l,
        "Which master?",
        Some("A master keeps your models and keys and runs the sessions."),
        None,
        iced::widget::column(cards).spacing(l.space(Spacing::Md)),
    )
}

fn cards<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let offers = form
        .target(&app.model)
        .and_then(|master| app.catalog.offers.get(&master));
    let kinds = kind::choices(offers);
    let has = |k: ProviderKind| kinds.iter().find(|c| c.0 == k).cloned();
    let mut col = iced::widget::column![].spacing(l.space(Spacing::Md));
    if let Some(choice) = has(ProviderKind::OpenRouter) {
        col = col.push(choice_card(
            l,
            "OpenRouter (recommended)",
            "Many models, one key. Browse a catalogue of models from many makers.",
            form.kind == Some(ProviderKind::OpenRouter),
            msg(ProfilesMsg::Kind(choice)),
        ));
    }
    if let Some(choice) = has(ProviderKind::OpenAi) {
        col = col.push(choice_card(
            l,
            "OpenAI-compatible",
            "OpenAI itself, or any server that speaks the same API, including local ones.",
            form.kind == Some(ProviderKind::OpenAi) && !form.local_server,
            msg(ProfilesMsg::Kind(choice)),
        ));
        col = col.push(choice_card(
            l,
            "Local model server",
            "Find models on a local OpenAI-compatible server before saving.",
            form.kind == Some(ProviderKind::OpenAi) && form.local_server,
            msg(ProfilesMsg::LocalServer),
        ));
    }
    let error = shown(app, form, Step::Provider, Field::Provider);
    field(l, "Provider", None::<&str>, error, col)
}
