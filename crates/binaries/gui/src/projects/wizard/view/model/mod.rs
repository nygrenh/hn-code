//! The model and mode pages.
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::view::{Fetch, Mode};
use iced::widget::{Space, column, row};
use iced::{Element, Fill};

use crate::app::{App, Message};
use crate::projects::ProfileChoice;
use crate::ui::Ctx;
use crate::wizard::{choice_card, field, outline, solid};

use super::super::check::choice_of;
use super::super::{Wizard, WizardMsg};
use super::m;

pub(super) fn model<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let Some(master) = w.inputs().master else {
        return l
            .label("Connect a master first.", Type::Body, p.amber)
            .into();
    };
    let label = app.wizard_master_label(Some(master));
    let retry = |text: String| {
        row![
            l.label(text, Type::Body, p.amber),
            Space::new().width(Fill),
            outline(l, "Try again", m(WizardMsg::Reload(master))),
        ]
    };
    let remote = app.profile_count_remote(master);
    match (remote.value, remote.fetch) {
        (None, Fetch::Idle | Fetch::InFlight) => l
            .label(format!("Reading your models from {label}…"), Type::Body, p.muted)
            .into(),
        (None, Fetch::Failed(_)) => retry(format!("Could not read the models from {label}.")).into(),
        (Some(0), _) => column![
            l.label("You have no models yet.", Type::Prose, p.text),
            l.label(
                "A model is the AI service hn-code talks to, such as OpenAI or OpenRouter, with your key for it.",
                Type::Small,
                p.muted
            ),
            row![solid(l, "Add a model", Some(m(WizardMsg::AddModel)))],
        ]
        .spacing(l.space(Spacing::Md))
        .into(),
        (Some(_), _) => list(app, l, w, master),
    }
}

fn list<'a>(
    app: &'a App,
    l: Ctx,
    w: &'a Wizard,
    master: client_state::re_exports::MasterId,
) -> Element<'a, Message> {
    let chosen = app
        .wizard_profile(w)
        .as_ref()
        .and_then(ProfileChoice::profile);
    let mut cards = column![].spacing(l.space(Spacing::Sm));
    for profile in app
        .catalog
        .offers
        .get(&master)
        .into_iter()
        .flat_map(|o| &o.profiles)
    {
        let detail = if profile.has_secret {
            profile.model.clone()
        } else {
            format!("{} · no key saved", profile.model)
        };
        cards = cards.push(choice_card(
            l,
            profile.name.as_str(),
            detail,
            chosen == Some(*profile.id.id()),
            m(WizardMsg::Profile(choice_of(profile))),
        ));
    }
    let help = "The session keeps its current model unless you pick another.";
    column![
        field(l, "Model", Some(help), None, cards),
        row![outline(l, "Add another model", m(WizardMsg::AddModel))],
    ]
    .spacing(l.space(Spacing::Md))
    .into()
}

pub(super) fn mode<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let p = l.pal;
    let label = app.wizard_master_label(w.inputs().master);
    let modes = w
        .master()
        .and_then(|master| app.catalog.offers.get(&master))
        .map(|o| o.modes.clone())
        .unwrap_or_default();
    if modes.is_empty() {
        return l
            .label(format!("Reading what {label} offers…"), Type::Body, p.muted)
            .into();
    }
    let allowed = w
        .existing
        .as_deref()
        .map(|rules| client_state::view::SessionPermissions::of(rules, w.environment));
    let mut cards = column![].spacing(l.space(Spacing::Sm));
    for mode in modes {
        let title = crate::labels::mode_name(mode);
        let detail = client_present::mode_effect(mode, allowed)
            .detail
            .map(std::borrow::Cow::into_owned)
            .unwrap_or_default();
        cards = cards.push(choice_card(
            l,
            title,
            detail,
            w.inputs().mode == mode,
            m(WizardMsg::Mode(mode)),
        ));
    }
    field(
        l,
        "How should hn-code work?",
        Some("You can change this later in the session's settings."),
        None,
        cards,
    )
}
