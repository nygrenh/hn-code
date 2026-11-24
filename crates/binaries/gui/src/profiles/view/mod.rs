//! The model profile screen: each master's profiles over the add form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::ProfileView;
use iced::widget::{
    Space, button, column, container, mouse_area, pick_list, row, scrollable, text_input,
};
use iced::{Center, Color, Element, Fill, mouse};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::icons::Icon;
use crate::projects::MasterChoice;
use crate::theme;
use crate::ui::{Look, MEDIUM, SEMIBOLD};

use super::{ProfileForm, ProfilesMsg};

const PANEL_W: f32 = 520.0;

fn msg(m: ProfilesMsg) -> Message {
    Message::Profiles(m)
}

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

fn profile_line<'a>(
    app: &'a App,
    l: Look,
    master: MasterId,
    profile: &'a ProfileView,
) -> Element<'a, Message> {
    let p = l.pal;
    let key = if profile.has_secret {
        "key stored"
    } else {
        "no key"
    };
    let rekey = app
        .profiles
        .as_ref()
        .and_then(|form| form.rekey.as_ref())
        .filter(|r| r.master == master && r.profile == *profile.id.id());
    let replace = (app.sink.is_some() && rekey.is_none()).then(|| {
        button(l.label("Replace key", 11.5, p.muted))
            .padding([2, 7])
            .style(theme::ghost(p, false, theme::R_SM))
            .on_press(msg(ProfilesMsg::RekeyStart(master, *profile.id.id())))
    });
    let line = row![
        l.label(profile.name.as_str(), 13.0, p.text).font(MEDIUM),
        l.label(
            format!("{} · {}", profile.provider_kind, profile.model),
            12.0,
            p.muted
        ),
        Space::new().width(Fill),
        l.label(key, 11.0, p.faint),
    ]
    .push(replace)
    .spacing(8)
    .align_y(Center);
    let mut out = column![line].spacing(4).padding([4, 4]);
    if let Some(rekey) = rekey {
        out = out.push(super::rekey::field(l, rekey));
    }
    out.into()
}

fn list<'a>(app: &'a App, l: Look) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![].spacing(2);
    for master in &app.model.masters {
        let refresh = l.icon_btn(
            Icon::Refresh,
            12.0,
            false,
            msg(ProfilesMsg::Refresh(master.id)),
        );
        col = col.push(
            row![
                l.label(master.label.as_str(), 11.5, p.faint).font(SEMIBOLD),
                Space::new().width(Fill),
                refresh,
            ]
            .align_y(Center),
        );
        let offers = app.catalog.offers.get(&master.id);
        let profiles = offers.map(|o| o.profiles.as_slice()).unwrap_or_default();
        if app.catalog.offers_failed.contains(&master.id) {
            col = col.push(l.label("Could not be listed; refresh to retry", 12.0, p.red));
        } else if profiles.is_empty() {
            col = col.push(l.label("No profiles listed", 12.0, p.faint));
        }
        for profile in profiles {
            col = col.push(profile_line(app, l, master.id, profile));
        }
    }
    col.into()
}

fn form<'a>(app: &'a App, l: Look, form: &'a ProfileForm) -> Element<'a, Message> {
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

/// The screen over a dimmed scrim; clicking the scrim closes it.
pub(crate) fn view<'a>(app: &'a App, l: Look) -> Option<Element<'a, Message>> {
    let state = app.profiles.as_ref()?;
    let p = l.pal;
    let header = row![
        l.label("Model profiles", 15.0, p.text).font(SEMIBOLD),
        Space::new().width(Fill),
        l.icon_btn(Icon::X, 14.0, false, msg(ProfilesMsg::Close)),
    ]
    .align_y(Center);
    let content = column![
        header,
        container(scrollable(list(app, l)).style(theme::scrollbar(p))).max_height(240),
        container(Space::new())
            .width(Fill)
            .height(1)
            .style(theme::flat(p.border)),
        form(app, l, state),
    ]
    .spacing(14);
    let panel = container(content)
        .padding(20)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(p.surface.into()),
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: 14.0.into(),
            },
            ..Default::default()
        });
    // Presses on the panel must not reach the scrim.
    let panel = mouse_area(panel).on_press(Message::Noop);
    let dim = Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.5 } else { 0.28 });
    let layer = container(container(panel).max_width(PANEL_W).width(Fill))
        .width(Fill)
        .height(Fill)
        .align_x(Center)
        .align_y(Center)
        .padding(16)
        .style(theme::flat(dim));
    Some(
        mouse_area(layer)
            .on_press(msg(ProfilesMsg::Close))
            .interaction(mouse::Interaction::Idle)
            .into(),
    )
}
